//! System's rounds report (console-api.md, "GET /api/rounds"), in the "Rounds and waits" fold at
//! the end of Work and from a read of its own (`client/rounds.rs`): fix rounds by cause, where
//! waiting went, the tickets that blocked others, merges with no help, parks and wait conditions,
//! over the last 7 days.
//! From `TABLES` wide each is a table; narrower, or at a larger text size, each row is its name
//! with its figures wrapping under it.

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::system::System;
use super::{Device, State, system_page};
use crate::client::rounds::Rounds;

const DAY: i64 = 86_400_000;
/// The window the report covers.
const WINDOW: i64 = 7 * DAY;
/// The rows "Blocked on a ticket" shows before "Show all <n>".
pub(super) const BLOCKED_ROWS: usize = 10;
/// The page's width from which the report draws tables.
const TABLES: f32 = 600.0;
/// A table's figure column.
const COLUMN: f32 = 84.0;

/// Whole seconds as minutes under an hour, else hours to one place: "20 min", "167.3 h".
pub(super) fn secs(s: u64) -> String {
    if s < 3600 {
        format!("{} min", (s + 30) / 60)
    } else {
        format!("{:.1} h", s as f64 / 3600.0)
    }
}

/// A cause, reason or condition as words: "spec_gap" is "spec gap".
fn words(s: &str) -> String {
    s.replace('_', " ")
}

fn tickets(n: u32) -> String {
    match n {
        1 => "1 ticket".into(),
        n => format!("{n} tickets"),
    }
}

/// " (since 2 Dec)" when the record starts after the window does, else nothing.
fn since(from: i64, now: i64) -> String {
    if from > now - WINDOW {
        format!(" (since {})", crate::time::date(super::local(from)))
    } else {
        String::new()
    }
}

/// Why `by_cause` is empty: no ticket needed a fix round, or none of the rounds was sent a
/// finding, so none has a cause.
pub(super) fn no_causes(r: &Rounds) -> String {
    let n: u32 = r
        .per_ticket
        .iter()
        .filter(|b| b.rounds != "0")
        .map(|b| b.tickets)
        .sum();
    if n == 0 {
        "No fix rounds in the last 7 days.".into()
    } else {
        format!(
            "{} needed fix rounds in the last 7 days; none was sent a finding, so none has a cause.",
            tickets(n)
        )
    }
}

/// One row of a table: its key, its name, its figures (an empty one is drawn blank), and the
/// ticket it opens.
struct Line {
    key: String,
    id: Option<String>,
    name: String,
    cells: Vec<String>,
    opens: Option<String>,
}

fn line(key: String, name: String, cells: Vec<String>) -> Line {
    Line {
        key,
        id: None,
        name,
        cells,
        opens: None,
    }
}

/// A row's name: the ticket's id before it when it has one.
fn name(l: &Line, k: &Kit) -> El {
    let mut out = row().gap(8.0).grow(1.0).min_w(0.0);
    if let Some(id) = &l.id {
        out = out.child(
            text(id.clone())
                .font(k.ty.small_medium)
                .color(k.c.text_muted)
                .shrink_by(0.0),
        );
    }
    out.child(
        text(l.name.clone())
            .font(k.ty.ui)
            .color(k.c.text_base)
            .wrap()
            .shrink()
            .min_w(0.0),
    )
}

/// The table: a head and a row per line, or, where it does not fit, each line's name with its
/// figures, each headed, wrapping under it.
fn table(key: &str, heads: &[&str], lines: Vec<Line>, tables: bool, k: &Kit) -> El {
    let mut out = col().key(format!("{key}-rows")).w_full().gap(6.0);
    if tables {
        let mut head = row().w_full().gap(8.0).child(
            text(heads[0].to_owned())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .grow(1.0)
                .min_w(0.0),
        );
        for h in &heads[1..] {
            head = head.child(
                text((*h).to_owned())
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .wrap()
                    .w(COLUMN),
            );
        }
        out = out.child(head);
    }
    for l in lines {
        let label = match &l.id {
            Some(id) => format!("{id} {}", l.name),
            None => l.name.clone(),
        };
        let mut r = if tables {
            let mut r = row().w_full().gap(8.0).child(name(&l, k));
            for c in &l.cells {
                r = r.child(
                    text(c.clone())
                        .font(k.ty.small)
                        .color(k.c.text_base)
                        .wrap()
                        .w(COLUMN),
                );
            }
            r
        } else {
            let mut figures = row().w_full().min_w(0.0).gap(10.0).flex_wrap();
            for (h, c) in heads[1..].iter().zip(&l.cells) {
                if !c.is_empty() {
                    figures = figures.child(
                        text(format!("{h} {c}"))
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .wrap(),
                    );
                }
            }
            col()
                .w_full()
                .gap(2.0)
                .child(row().w_full().child(name(&l, k)))
                .child(figures)
        };
        r = r.key(l.key).py(2.0);
        if let Some(id) = l.opens {
            r = r
                .role("button")
                .label(label)
                .on_press(move |st: &mut State| super::ticket::open(st, id.clone()));
        }
        out = out.child(r);
    }
    out
}

/// A sentence in place of a table.
fn says(key: String, words: String, k: &Kit) -> El {
    text(words)
        .font(k.ty.ui)
        .color(k.c.text_muted)
        .wrap()
        .w_full()
        .key(key)
}

/// A heading and its body, with no summary: dimmed while `yardd` does not answer.
fn part(key: &str, heading: String, body: Vec<El>, as_of: Option<i64>, k: &Kit) -> El {
    let summary = match as_of {
        Some(at) => format!("as of {}", super::when(at)),
        None => String::new(),
    };
    let mut head = row().w_full().gap(8.0).center_y().flex_wrap().child(
        text(heading)
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .wrap()
            .min_w(0.0)
            .key(format!("{key}-head")),
    );
    if !summary.is_empty() {
        head = head.child(text(summary).font(k.ty.small).color(k.c.text_muted));
    }
    let out = col()
        .key(key.to_owned())
        .w_full()
        .gap(8.0)
        .child(head)
        .children(body);
    if as_of.is_some() {
        out.opacity(0.55)
    } else {
        out
    }
}

fn causes(r: &Rounds, tables: bool, as_of: Option<i64>, k: &Kit) -> El {
    let body = if r.by_cause.is_empty() {
        says("rounds-causes-none".into(), no_causes(r), k)
    } else {
        let lines = r
            .by_cause
            .iter()
            .map(|c| {
                line(
                    format!("rounds-cause-{}", c.cause),
                    words(&c.cause),
                    vec![format!("{:.1}", c.rounds), format!("{}%", c.share)],
                )
            })
            .collect();
        table(
            "rounds-causes",
            &["Cause", "Rounds", "Share"],
            lines,
            tables,
            k,
        )
    };
    let over = text(format!("Over {} merged.", tickets(r.tickets)))
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
        .w_full();
    part(
        "rounds-causes",
        "Fix rounds by cause, last 7 days".into(),
        vec![body, over],
        as_of,
        k,
    )
}

fn held(r: &Rounds, now: i64, tables: bool, as_of: Option<i64>, k: &Kit) -> El {
    let unseen = secs(r.unseen_secs);
    let body = if r.held.is_empty() {
        says(
            "rounds-held-none".into(),
            format!("No ticket waited in this window. Not recorded: {unseen}."),
            k,
        )
    } else {
        let mut lines: Vec<Line> = r
            .held
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let on = h
                    .host
                    .as_ref()
                    .map_or(String::new(), |h| format!(" on {h}"));
                line(
                    format!("rounds-held-{i}"),
                    format!("{}{on}", words(&h.reason)),
                    vec![
                        h.tickets.to_string(),
                        secs(h.total_secs),
                        secs(h.median_secs),
                        secs(h.p90_secs),
                        h.peak_tickets.to_string(),
                        secs(h.lane_secs),
                    ],
                )
            })
            .collect();
        let blank = || String::new();
        lines.push(line(
            "rounds-held-unseen".into(),
            "Not recorded".into(),
            vec![blank(), unseen, blank(), blank(), blank(), blank()],
        ));
        let heads = [
            "Reason",
            "Tickets",
            "Total",
            "Median",
            "90th percentile",
            "Most at once",
            "Holding a lane",
        ];
        table("rounds-held", &heads, lines, tables, k)
    };
    // Parked, held and blocked tickets are not in the table: the note opens the parks report.
    let note = text("Parked, held and blocked tickets are in the parks report.")
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
        .w_full()
        .key("rounds-held-parks")
        .role("link")
        .label("Parked, held and blocked tickets are in the parks report.")
        .on_press(|st: &mut State| {
            if let Some(s) = super::system::find(st) {
                s.to_section = Some("rounds-parks");
            }
        });
    part(
        "rounds-held",
        format!("Where waiting went, last 7 days{}", since(r.held_from, now)),
        vec![body, note],
        as_of,
        k,
    )
}

fn blocked(r: &Rounds, all: bool, now: i64, tables: bool, as_of: Option<i64>, k: &Kit) -> El {
    let mut body = Vec::new();
    if r.blocked.is_empty() {
        body.push(says("rounds-blocked-none".into(), "None.".into(), k));
    } else {
        let shown = if all { r.blocked.len() } else { BLOCKED_ROWS };
        let lines = r
            .blocked
            .iter()
            .take(shown)
            .map(|b| Line {
                key: format!("rounds-blocked-{}", b.ticket),
                id: Some(b.ticket.clone()),
                name: b.title.clone(),
                cells: vec![
                    b.state.clone(),
                    b.tickets.to_string(),
                    secs(b.total_secs),
                    secs(b.sole_secs),
                ],
                opens: Some(b.ticket.clone()),
            })
            .collect();
        let heads = [
            "Blocking ticket",
            "State",
            "Tickets",
            "Total",
            "Only blocker (upper bound)",
        ];
        body.push(table("rounds-blocked", &heads, lines, tables, k));
    }
    if r.blocked.len() > BLOCKED_ROWS {
        let words = if all {
            "Show fewer".to_owned()
        } else {
            format!("Show all {}", r.blocked.len())
        };
        body.push(
            row().child(
                Button::new(words)
                    .variant(ButtonVariant::Neutral)
                    .on_press(|st: &mut State| {
                        if let Some(s) = super::system::find(st) {
                            s.blocked_all = !s.blocked_all;
                        }
                    })
                    .build(k)
                    .key("rounds-blocked-all"),
            ),
        );
    }
    part(
        "rounds-blocked",
        format!(
            "Blocked on a ticket, last 7 days{}",
            since(r.blocked_from, now)
        ),
        body,
        as_of,
        k,
    )
}

fn parks(r: &Rounds, now: i64, tables: bool, as_of: Option<i64>, k: &Kit) -> Vec<El> {
    let u = &r.unassisted;
    let unassisted = part(
        "rounds-unassisted",
        format!(
            "Merged with no help, last 7 days: {} of {}",
            u.count, u.total
        ),
        vec![
            text("No park and no hand between claim and merge.")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .w_full(),
        ],
        as_of,
        k,
    );
    let parks = if r.parks.is_empty() {
        says("rounds-parks-none".into(), "None.".into(), k)
    } else {
        let lines = r
            .parks
            .iter()
            .map(|p| {
                line(
                    format!("rounds-park-{}", p.reason),
                    words(&p.reason),
                    vec![
                        p.count.to_string(),
                        secs(p.median_secs),
                        secs(p.p90_secs),
                        format!("{}%", p.repeat_share),
                    ],
                )
            })
            .collect();
        let heads = ["Reason", "Parks", "Median", "90th percentile", "Repeated"];
        table("rounds-parks", &heads, lines, tables, k)
    };
    let waits = if r.waits.is_empty() {
        says("rounds-waits-none".into(), "None.".into(), k)
    } else {
        let lines = r
            .waits
            .iter()
            .map(|w| {
                line(
                    format!("rounds-wait-{}", w.condition),
                    w.condition.clone(),
                    vec![
                        w.opened.to_string(),
                        secs(w.open_secs),
                        w.peak_tickets.to_string(),
                    ],
                )
            })
            .collect();
        let heads = ["Condition", "Opened", "Time open", "Most tickets"];
        table("rounds-waits", &heads, lines, tables, k)
    };
    vec![
        unassisted,
        part(
            "rounds-parks",
            "Parks, last 7 days".into(),
            vec![parks],
            as_of,
            k,
        ),
        part(
            "rounds-waits",
            format!("Wait conditions, last 7 days{}", since(r.waits_from, now)),
            vec![waits],
            as_of,
            k,
        ),
    ]
}

/// Work's "Rounds and waits" fold: its row, and while open the report, "Loading" before the
/// first read lands, or that read's failure with "Try again".
pub(super) fn fold(s: &System, device: &Device, k: &Kit) -> El {
    let open = s.kept.rounds_open;
    let head = row()
        .key("rounds-fold")
        .w_full()
        .min_h(32.0)
        .gap(6.0)
        .center_y()
        .role("button")
        .label("Rounds and waits")
        .expanded(open)
        .on_press(super::system_tabs::toggle_rounds)
        .child(
            text("Rounds and waits")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .wrap(),
        )
        .child(
            text(if open { "▾" } else { "▸" })
                .font(k.ty.ui)
                .color(k.c.text_faint)
                .a11y_hidden(),
        );
    let out = col().key("rounds").w_full().gap(16.0).child(head);
    if !open {
        return out;
    }
    let says = |words: &str, key: &str| {
        text(words.to_owned())
            .font(k.ty.ui)
            .color(k.c.text_muted)
            .wrap()
            .key(key.to_owned())
    };
    match &s.rounds {
        Some(r) => out.children(view(s, r, device, k)),
        None if s.rounds_bad > 0 => out.child(
            col()
                .gap(8.0)
                .child(says("Could not read the rounds report", "rounds-error"))
                .child(
                    row().child(
                        Button::new("Try again")
                            .on_press(super::system::retry_rounds)
                            .build(k)
                            .key("rounds-try-again"),
                    ),
                ),
        ),
        None => out.child(says("Loading", "rounds-loading")),
    }
}

/// The report's sections, in the web console's order: fix rounds by cause, where waiting went,
/// blocked on a ticket, then merged with no help, parks and wait conditions.
fn view(s: &System, r: &Rounds, device: &Device, k: &Kit) -> Vec<El> {
    // While `yardd` does not answer, or the report's own read failed, the report is as of the
    // read that drew it.
    let as_of = if s.failed_at.is_some() || s.rounds_failed {
        Some(s.rounds_at)
    } else {
        None
    };
    let now = as_of.unwrap_or_else(|| (device.now)());
    let tables = system_page::content(device.pane[0]) >= TABLES && k.text_scale() <= 1.0;
    let mut out = vec![
        causes(r, tables, as_of, k),
        held(r, now, tables, as_of, k),
        blocked(r, s.blocked_all, now, tables, as_of, k),
    ];
    out.extend(parks(r, now, tables, as_of, k));
    out
}

#[cfg(test)]
mod tests {
    use rune::Runtime;
    use serde_json::{Value, json};

    use super::*;
    use std::sync::Arc;

    use crate::fixtures::Fake;
    use crate::fixtures::rounds::ROUNDS;
    use crate::ui::Screen;
    use crate::ui_tests::{
        KEPT, NOW, PHONE, WIDE, compare, has, home_settled, kept, read, rect, runtime, texts, until,
    };

    fn shows(rt: &Runtime<State>, words: &str) -> bool {
        texts(rt).iter().any(|t| t == words)
    }

    /// Opens Work and its "Rounds and waits" fold.
    fn unfold(rt: &mut Runtime<State>) {
        until(rt, super::super::system_tests::settled);
        rt.frame(1.0 / 60.0);
        super::super::system_tests::tab(rt, "work");
        super::super::system_tests::click(rt, "rounds-fold");
        rt.frame(1.0 / 60.0);
    }

    /// System with `report` as its rounds report in Work's open fold.
    fn opened(report: &str, size: (f32, f32)) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/rounds", report);
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| super::super::system::open(st));
        unfold(&mut rt);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if s.rounds.is_some()),
        );
        rt.frame(1.0 / 60.0);
        rt
    }

    fn to(rt: &mut Runtime<State>, key: &str) {
        let key = key.to_owned();
        rt.update(move |_, tx| tx.scroll_into_view_in("system-list", &key));
        rt.frame(1.0 / 60.0);
    }

    fn edited(edit: impl FnOnce(&mut Value)) -> String {
        let mut v: Value = serde_json::from_str(ROUNDS).unwrap();
        edit(&mut v);
        v.to_string()
    }

    #[test]
    fn a_failed_report_read_shows_stale_or_unavailable() {
        // Later: the report read fails after one landed while /api/system still answers.
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| super::super::system::open(st));
        unfold(&mut rt);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if s.rounds.is_some()),
        );
        rt.frame(1.0 / 60.0);
        let dim = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("rounds-causes"))
                .expect("no rounds-causes")
                .opacity
        };
        to(&mut rt, "rounds-causes");
        assert_eq!(dim(&rt), 1.0, "a fresh report is not dimmed");
        // A valid object that is not a report is a failed read too: the last report stays.
        for bad in ["not json", "{}"] {
            fake.serve("/api/rounds", bad);
            rt.update(|st, _| super::super::system::refresh(st));
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::System(s) if s.rounds_failed && !s.busy()),
            );
            rt.frame(1.0 / 60.0);
            to(&mut rt, "rounds-causes");
            assert!(
                texts(&rt).iter().any(|t| t.starts_with("as of ")),
                "{bad}: {:?}",
                texts(&rt)
            );
            assert!(dim(&rt) < 1.0, "{bad}: the stale report is dimmed");
            assert!(
                shows(&rt, "Fix rounds by cause, last 7 days"),
                "{bad}: kept"
            );
            fake.serve("/api/rounds", ROUNDS);
            rt.update(|st, _| super::super::system::refresh(st));
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::System(s) if !s.rounds_failed && !s.busy()),
            );
        }
        // First: never landed -> says so.
        let fake = Arc::new(Fake::console());
        fake.serve("/api/rounds", "not json");
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| super::super::system::open(st));
        unfold(&mut rt);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if s.rounds_failed),
        );
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "rounds-error"));
    }

    #[test]
    fn a_report_whose_read_failed_is_still_stale_when_system_is_reopened() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| super::super::system::open(st));
        unfold(&mut rt);
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if s.rounds.is_some()),
        );
        fake.serve("/api/rounds", "not json");
        rt.update(|st, _| super::super::system::refresh(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if s.rounds_failed && !s.busy()),
        );
        // Leaves System and opens it again with the new read of the report still out: whether
        // the report drawn says it is old.
        let reopened = |rt: &mut Runtime<State>| {
            rt.frame(1.0 / 60.0);
            crate::ui_tests::click(rt, "back");
            fake.hold_reads("/api/rounds");
            rt.update(|st, _| super::super::system::open(st));
            rt.frame(1.0 / 60.0);
            to(rt, "rounds-causes");
            assert!(shows(rt, "Fix rounds by cause, last 7 days"));
            texts(rt).iter().any(|t| t.starts_with("as of "))
        };
        fake.serve("/api/rounds", ROUNDS);
        assert!(reopened(&mut rt), "{:?}", texts(&rt));
        fake.release_reads();
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if !s.rounds_failed && !s.busy()),
        );
        // A read that succeeds since clears it from what is kept too.
        assert!(!reopened(&mut rt), "{:?}", texts(&rt));
        fake.release_reads();
    }

    #[test]
    fn a_report_that_stalls_holds_up_nothing() {
        let fake = Arc::new(Fake::console());
        fake.hold_reads("/api/rounds");
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| super::super::system::open(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if matches!(s.read, super::super::system::Read::Ready(_))),
        );
        rt.frame(1.0 / 60.0);
        super::super::system_tests::tab(&mut rt, "work");
        super::super::system_tests::click(&mut rt, "rounds-fold");
        assert!(has(&rt, "rounds-loading"), "{:?}", texts(&rt));
        assert!(has(&rt, "system-work"), "the report held up Work");
        assert!(st_rounds(&mut rt).is_none(), "the report is still out");
        fake.release_reads();
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if s.rounds.is_some()),
        );
    }

    fn st_rounds(rt: &mut Runtime<State>) -> Option<()> {
        read(rt, |st| match st.top() {
            Screen::System(s) => s.rounds.as_ref().map(|_| ()),
            _ => None,
        })
    }

    #[test]
    fn a_refresh_while_the_report_is_out_still_lets_it_land() {
        let fake = Arc::new(Fake::console());
        fake.hold_reads("/api/rounds");
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| super::super::home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| super::super::system::open(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if !s.busy()),
        );
        rt.frame(1.0 / 60.0);
        super::super::system_tests::tab(&mut rt, "work");
        super::super::system_tests::click(&mut rt, "rounds-fold");
        // A second read starts while the first one's report is still out.
        rt.update(|st, _| super::super::system::refresh(st));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if !s.busy()),
        );
        fake.release_reads();
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::System(s) if s.rounds.is_some()),
        );
    }

    #[test]
    fn a_newer_failed_report_does_not_drop_an_older_whole_one() {
        let mut rt = opened(ROUNDS, PHONE);
        let report: Rounds = serde_json::from_str(ROUNDS).unwrap();
        // Reads 11 and 12 are out; 12 fails and lands first, then 11's report lands.
        rt.update(move |st, _| {
            super::super::system::land_rounds_for_test(st, 12, 5, None);
            super::super::system::land_rounds_for_test(st, 11, 4, Some(report));
        });
        rt.frame(1.0 / 60.0);
        let (failed, at) = read(&mut rt, |st| match st.top() {
            Screen::System(s) => (s.rounds_failed, s.rounds_at),
            _ => (false, 0),
        });
        assert!(failed, "the newest read failed, so the report is stale");
        assert_eq!(at, 4, "the older whole report is kept");
    }

    #[test]
    fn durations_read_as_minutes_or_hours() {
        assert_eq!(secs(0), "0 min");
        assert_eq!(secs(1200), "20 min");
        assert_eq!(secs(3599), "60 min");
        assert_eq!(secs(3600), "1.0 h");
        assert_eq!(secs(602_400), "167.3 h");
    }

    #[test]
    fn the_report_is_drawn_on_the_phone_and_1200_wide() {
        for (size, name) in [(PHONE, "rounds-390"), (WIDE, "rounds-1200")] {
            let mut rt = opened(ROUNDS, size);
            to(&mut rt, "rounds-causes");
            for words in [
                "Fix rounds by cause, last 7 days",
                "spec gap",
                "Over 3 tickets merged.",
                "Where waiting went, last 7 days",
                "lane cap on box",
                "Not recorded",
                "Blocked on a ticket, last 7 days",
                "Stuck",
                "Merged with no help, last 7 days: 2 of 3",
                "Parks, last 7 days",
                "ci failed",
                "Wait conditions, last 7 days",
                "host:box",
            ] {
                assert!(shows(&rt, words), "{name}: no {words:?}: {:?}", texts(&rt));
            }
            if size == WIDE {
                // A table: its head, and the figures in their own columns.
                for words in [
                    "Cause",
                    "Share",
                    "50%",
                    "167.3 h",
                    "Only blocker (upper bound)",
                    "Time open",
                ] {
                    assert!(shows(&rt, words), "{name}: no {words:?}");
                }
            } else {
                // A row's figures wrap under its name, each headed.
                for words in [
                    "Share 50%",
                    "Total 167.3 h",
                    "Only blocker (upper bound) 30 min",
                    "Time open 15 min",
                ] {
                    assert!(shows(&rt, words), "{name}: no {words:?}: {:?}", texts(&rt));
                }
            }
            assert!(
                !has(&rt, "rounds-blocked-all"),
                "one blocking ticket needs no Show all"
            );
            compare(&mut rt, name);
        }
    }

    #[test]
    fn an_empty_report_says_none_in_each_section() {
        let empty = json!({
            "tickets": 0,
            "per_ticket": [{"rounds": "0", "tickets": 0}, {"rounds": "1", "tickets": 0}],
            "fix_ci_rounds": 0, "by_cause": [], "description_notes": [], "park_moves": [],
            "parks": [], "waits": [], "waits_from": NOW - DAY,
            "held": [], "held_from": NOW - 2 * DAY, "unseen_secs": 3600,
            "blocked": [], "blocked_from": NOW - 8 * DAY,
            "unassisted": {"count": 0, "total": 0}
        });
        let mut rt = opened(&empty.to_string(), PHONE);
        to(&mut rt, "rounds-causes");
        for words in [
            "No fix rounds in the last 7 days.",
            "Over 0 tickets merged.",
            "Where waiting went, last 7 days (since 30 Nov)",
            "No ticket waited in this window. Not recorded: 1.0 h.",
            "Blocked on a ticket, last 7 days",
            "Merged with no help, last 7 days: 0 of 0",
            "Wait conditions, last 7 days (since 1 Dec)",
        ] {
            assert!(shows(&rt, words), "no {words:?}: {:?}", texts(&rt));
        }
        let nones = texts(&rt).iter().filter(|t| *t == "None.").count();
        assert_eq!(nones, 3, "Blocked, Parks and Wait conditions say None.");
        compare(&mut rt, "rounds-empty");
    }

    #[test]
    fn rounds_with_no_finding_say_how_many_tickets_needed_them() {
        let mut r: Rounds = serde_json::from_str(ROUNDS).unwrap();
        r.by_cause.clear();
        assert_eq!(
            no_causes(&r),
            "2 tickets needed fix rounds in the last 7 days; none was sent a finding, so none has a cause."
        );
        let body = edited(|v| v["by_cause"] = json!([]));
        let rt = opened(&body, WIDE);
        assert!(shows(&rt, &no_causes(&r)));
        assert!(!shows(&rt, "Cause"));
    }

    #[test]
    fn blocked_shows_ten_then_all_in_place_and_fewer_again() {
        let body = edited(|v| {
            v["blocked"] = (1..=12)
                .map(|i| json!({"ticket": format!("t-{i}"), "title": format!("Blocker {i}"), "state": "open",
                    "tickets": 1, "total_secs": 100 * (13 - i), "sole_secs": 60}))
                .collect();
        });
        let mut rt = opened(&body, PHONE);
        let rows = |rt: &Runtime<State>| {
            (1..=12)
                .filter(|i| has(rt, &format!("rounds-blocked-t-{i}")))
                .count()
        };
        assert_eq!(rows(&rt), BLOCKED_ROWS);
        assert!(shows(&rt, "Show all 12"));
        to(&mut rt, "rounds-blocked-all");
        rt.click("rounds-blocked-all");
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&rt), 12);
        assert!(shows(&rt, "Show fewer"));
        to(&mut rt, "rounds-blocked-all");
        rt.click("rounds-blocked-all");
        rt.frame(1.0 / 60.0);
        assert_eq!(rows(&rt), BLOCKED_ROWS);
        assert!(shows(&rt, "Show all 12"));
    }

    #[test]
    fn a_blocking_ticket_opens_its_page_and_the_note_opens_parks() {
        let mut rt = opened(ROUNDS, PHONE);
        to(&mut rt, "rounds-held-parks");
        rt.click("rounds-held-parks");
        rt.frame(1.0 / 60.0);
        let [_, top, _, _] = rect(&rt, "rounds-parks");
        let [_, list, _, h] = rect(&rt, "system-list");
        assert!(top >= list && top < list + h, "Parks is in view");
        to(&mut rt, "rounds-blocked-t-5");
        rt.click("rounds-blocked-t-5");
        rt.frame(1.0 / 60.0);
        let id = read(&mut rt, |st| match st.top() {
            Screen::Ticket(t) => Some(t.id.clone()),
            _ => None,
        });
        assert_eq!(id.as_deref(), Some("t-5"));
    }
}
