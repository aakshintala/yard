//! System's Work tab as console-api.md's "System" draws it: the three counts, the switch between
//! the Running, Parked and Waiting lists, and their two-line rows.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::system::{List, System};
use super::system_page::{Opens, opener, section, span};
use super::{Fit, State, home};
use crate::client::system as client;

fn parked(sys: &client::System) -> Vec<&client::Waiting> {
    let mut out: Vec<_> = sys
        .waiting
        .iter()
        .filter(|w| w.kind == "owner" || w.kind == "role")
        .collect();
    out.sort_by_key(|w| std::cmp::Reverse(w.since.unwrap_or(0)));
    out
}

fn ready(sys: &client::System) -> Vec<&client::Waiting> {
    sys.waiting.iter().filter(|w| w.kind == "ready").collect()
}

/// A work row, in two lines: the ticket, its title and the time it has been so, then, quieter,
/// what is known of it, wrapping.
fn work_row(
    key: String,
    ticket: &str,
    title: &str,
    time: Option<String>,
    rest: Vec<String>,
    k: &Kit,
) -> El {
    let id = ticket.to_owned();
    let number = k.text_size(44.0);
    let mut head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(
            text(ticket.to_owned())
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .w(number),
        )
        .child(
            text(title.to_owned())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .fit(k)
                .grow(1.0)
                .min_w(0.0),
        );
    if let Some(time) = time {
        head = head.child(text(time).font(k.ty.small).color(k.c.text_muted));
    }
    let mut line = row()
        .w_full()
        .min_w(0.0)
        .pl(number + 10.0)
        .gap(10.0)
        .flex_wrap();
    for part in rest {
        line = line.child(text(part).font(k.ty.small).color(k.c.text_muted).wrap());
    }
    col()
        .key(key)
        .w_full()
        .py(4.0)
        .gap(2.0)
        .role("button")
        .label(format!("{ticket} {title}"))
        .on_press(opener(Opens::Ticket(id)))
        .child(head)
        .child(line)
}

/// The tickets Work lists, over its three lists.
pub(super) fn work_count(sys: &client::System) -> usize {
    sys.running.len() + parked(sys).len() + ready(sys).len()
}

/// "<n> running, <m> parked, <k> waiting": Work's heading and Overview's Work line.
pub(super) fn work_summary(sys: &client::System) -> String {
    format!(
        "{} running, {} parked, {} waiting",
        sys.running.len(),
        parked(sys).len(),
        ready(sys).len()
    )
}

/// Work: the three counts and a switch between the lists, Running first.
pub(super) fn work(
    s: &System,
    sys: &client::System,
    now: i64,
    down: Option<i64>,
    at: i64,
    k: &Kit,
) -> El {
    let parked = parked(sys);
    let ready = ready(sys);
    let counts = [
        (List::Running, "Running", sys.running.len()),
        (List::Parked, "Parked", parked.len()),
        (List::Waiting, "Waiting", ready.len()),
    ];
    // Where the heading's line leaves the three buttons no room, they wrap onto a line of their
    // own and onto more, none hidden.
    let mut switch = row()
        .key("work-switch")
        .flex_wrap()
        .shrink()
        .min_w(0.0)
        .gap(2.0);
    for (list, name, n) in counts {
        switch = switch.child(
            Button::new(format!("{name} {n}"))
                .variant(if s.list == list {
                    ButtonVariant::Neutral
                } else {
                    ButtonVariant::Ghost
                })
                .on_press(move |st: &mut State| {
                    if let Some(s) = super::system::find(st) {
                        s.list = list;
                    }
                })
                .build(k)
                .key(format!("work-{}", name.to_lowercase())),
        );
    }
    let mut body = col().w_full().gap(2.0);
    if sys.ready_any_lane > 0 {
        body = body.child(
            text(format!(
                "{} ready and waiting for any lane.",
                sys.ready_any_lane
            ))
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap(),
        );
    }
    let empty = |words: &str| {
        text(words.to_owned())
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap()
    };
    match s.list {
        List::Running => {
            for r in &sys.running {
                let mut rest = vec![r.step.clone()];
                rest.extend(r.host.clone());
                body = body.child(work_row(
                    format!("running-{}", r.ticket),
                    &r.ticket,
                    &r.title,
                    r.since.map(|t| span(now - t)),
                    rest,
                    k,
                ));
            }
            if sys.running.is_empty() {
                body = body.child(empty("Nothing is running."));
            }
        }
        List::Parked => {
            for w in &parked {
                let mut rest = Vec::new();
                rest.extend(w.park.as_ref().map(|p| p.cause.clone()));
                rest.extend(w.on.as_deref().map(home::name));
                body = body.child(work_row(
                    format!("parked-{}", w.ticket),
                    &w.ticket,
                    &w.title,
                    w.since.map(|t| span(now - t)),
                    rest,
                    k,
                ));
            }
            if parked.is_empty() {
                body = body.child(empty("Nothing is parked."));
            }
        }
        List::Waiting => {
            for w in &ready {
                let why = w.why.as_ref().map_or("Not looked at yet".into(), |y| {
                    crate::client::system::rental_wait(
                        &y.reason,
                        y.cause.as_deref(),
                        y.host.as_deref(),
                    )
                    .or_else(|| y.detail.clone())
                    .unwrap_or_else(|| y.reason.replace('_', " "))
                });
                body = body.child(work_row(
                    format!("waiting-{}", w.ticket),
                    &w.ticket,
                    &w.title,
                    w.since.map(|t| span(now - t)),
                    vec![why],
                    k,
                ));
            }
            if ready.is_empty() {
                body = body.child(empty("Nothing waits for a lane."));
            }
        }
    }
    let summary = work_summary(sys);
    section(
        "system-work",
        "Work",
        summary,
        down.map(|_| at),
        Some(switch),
        body,
        k,
    )
}

/// Phases, under Work: how many started tickets of every repo are in each, and how long the
/// waiting ones have waited. `None` from a server that does not count them.
pub(super) fn phases(sys: &client::System, down: Option<i64>, k: &Kit) -> Option<El> {
    if sys.phases.is_empty() {
        return None;
    }
    let mut body = col().w_full().gap(4.0);
    for p in &sys.phases {
        let name = match p.phase.as_str() {
            "lane" => "Lane or next job",
            "writing" => "Writing and fixing",
            "review" => "Review",
            "checks" => "Checks",
            "github" => "GitHub tests",
            "merge" => "Waiting to merge",
            other => other,
        };
        let mut line = row()
            .key(format!("phase-{}", p.phase))
            .w_full()
            .gap(10.0)
            .flex_wrap()
            .child(text(name.to_owned()).font(k.ty.ui).color(k.c.text_base))
            .child(
                text(p.tickets.to_string())
                    .font(k.ty.small_medium)
                    .color(k.c.text_base),
            );
        let mut waiting = format!("{} waiting", p.waiting);
        if let (Some(median), Some(longest)) = (p.median_ms, p.longest_ms) {
            waiting += &format!(", median {}, longest {}", span(median), span(longest));
        }
        line = line.child(text(waiting).font(k.ty.small).color(k.c.text_muted).wrap());
        body = body.child(line);
    }
    let out = section(
        "system-phases",
        "Phases",
        format!("{} stopped", sys.stopped),
        None,
        None,
        body,
        k,
    );
    // The Work header above already says when a kept read is from: this only dims with it.
    Some(if down.is_some() {
        out.opacity(0.55)
    } else {
        out
    })
}
