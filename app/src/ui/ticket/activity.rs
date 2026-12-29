//! The ticket page's Activity: its phases and their steps (console-api.md, "The ticket page").

use rune::{Align, El, TextStyle, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Ticket, capital, expand_all, find, listed, nothing, toggle_phase};
use crate::client::nav::Nav;
use crate::client::ticket::{self as client, Detail, Entry, Phase, Stand};
use crate::ui::{State, channel, home, icons};

/// How many times its font size the widest time takes, "30 May 00:00 · 59 min", and some to spare
/// for a device's wider face.
const WIDEST_TIME: f32 = 11.5;

/// Under this a phase's length reads "<1 min".
const MINUTE: i64 = 60_000;

/// Activity: the phases newest first, each open as the page keeps it, with "Expand all". An open
/// phase's steps are oldest first. A read with no phases shows its steps as one list, a failed step
/// standing out. Every time stands on the right, on one edge.
pub(super) fn activity(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    let mut s = col().key("ticket-activity").w_full().gap(8.0).on_layout(
        move |st: &mut State, [_, _, width, _]: [f32; 4]| {
            if let Some(t) = find(st, at) {
                t.activity_width = width;
            }
        },
    );
    let font = time_font(t.activity_width, k);
    if d.phases.is_empty() {
        if d.steps.is_empty() {
            return s.child(nothing("No activity yet.", k));
        }
        let mut above = None;
        for (j, e) in d.steps.iter().enumerate() {
            let time = step_time(e.at, &mut above);
            let words = line(e.text.clone(), e.state == "bad", k);
            s = s.child(timed(words, time, font, k).key(format!("step-{j}")));
        }
        return s;
    }
    if t.open.iter().any(|o| !o) {
        s = s.child(
            row().w_full().justify_end().child(
                Button::new("Expand all")
                    .variant(ButtonVariant::Ghost)
                    .on_press(expand_all(at))
                    .build(k)
                    .key("ticket-expand"),
            ),
        );
    }
    let mut rows = Vec::new();
    for (i, p) in d.phases.iter().enumerate().rev() {
        let open = t.open.get(i).copied().unwrap_or(false);
        let mut phase = col().w_full().child(head(p, i, open, at, font, k));
        if open {
            let mut steps = col()
                .key(format!("phase-{i}-steps"))
                .w_full()
                .pl(gutter(k))
                .pb(12.0)
                .gap(6.0);
            let mut above = p.from;
            for (j, e) in p.steps.iter().enumerate() {
                let time = step_time(e.at, &mut above);
                steps = steps.child(step(e, time, t.nav.as_ref(), format!("{i}-{j}"), font, k));
            }
            phase = phase.child(steps);
        }
        rows.push(phase);
    }
    s.child(listed("ticket-phases", rows, k))
}

/// How far a phase's name, and so its steps' words, stand from the left edge: the mark and the gap.
fn gutter(k: &Kit) -> f32 {
    k.ty.ui.size + 8.0
}

/// A phase's row: its mark, name and time on the first line, its outcome under the name, out to
/// the time's right edge. A folded phase's outcome is cut after two lines.
fn head(p: &Phase, i: usize, open: bool, at: u64, font: TextStyle, k: &Kit) -> El {
    let (glyph, ink) = match p.state.as_str() {
        "now" => (&icons::RUNNING, k.c.text_base),
        "parked" => (&icons::DOT, k.c.warning.fg),
        _ => (&icons::CHECK, k.c.text_muted),
    };
    let name = text(p.name.clone())
        .font(k.ty.ui_medium)
        .color(k.c.text_base)
        .wrap()
        .grow(1.0)
        .flex_basis(k.ty.ui.size * 8.0)
        .shrink_by(1.0);
    let fold = icons::fold(open, k.ty.ui.size, k.c.text_faint);
    let mut first = row()
        .w_full()
        .flex_wrap()
        .justify_end()
        .items_baseline()
        .gap(8.0)
        .child(name);
    first = match p.from {
        Some(from) => first.child(time_column(phase_time(from, p.to), Some(fold), font, k)),
        None => first.child(tail(Some(fold), k)),
    };
    let mut words = col().grow(1.0).min_w(0.0).gap(4.0).child(first);
    if let Some(outcome) = p.outcome.clone().filter(|o| !o.is_empty()) {
        let outcome = text(outcome).font(k.ty.small).color(k.c.text_muted);
        let outcome = if open {
            outcome.wrap()
        } else {
            outcome.max_lines(2)
        };
        // The chevron stands right of the time's edge.
        words = words.child(col().w_full().pr(gutter(k)).child(outcome));
    }
    let line = k.ty.ui_medium.size * 1.25;
    row()
        .key(format!("phase-{i}"))
        .w_full()
        .gap(8.0)
        .py(10.0)
        .items_start()
        .role("button")
        .label(p.name.clone())
        .expanded(open)
        .on_press(toggle_phase(at, i))
        .child(
            row().h(line).center_y().child(
                rune::icon(glyph, k.ty.ui.size)
                    .color(ink)
                    .label(p.state.clone()),
            ),
        )
        .child(words)
}

/// A time as shown and as read aloud.
struct Time {
    shown: String,
    read: String,
}

/// A phase's time: its start and how long it took, or its start alone while it has not ended.
fn phase_time(from: i64, to: Option<i64>) -> Time {
    let start = crate::ui::when(from);
    let Some(to) = to else {
        return Time {
            read: start.clone(),
            shown: start,
        };
    };
    let (short, full) = if to - from < MINUTE {
        ("<1 min".to_owned(), "under a minute".to_owned())
    } else {
        crate::time::span(from, to)
    };
    Time {
        shown: format!("{start} · {short}"),
        read: format!("{start}, {full}"),
    }
}

/// A step's time: the clock alone, with its date only when its day differs from `above`, the line
/// above it, which becomes this step's.
fn step_time(at: Option<i64>, above: &mut Option<i64>) -> Option<Time> {
    let at = at?;
    let day = |ms: i64| {
        let t = crate::ui::local(ms);
        (t.year, t.month, t.day)
    };
    let shown = if above.replace(at).is_some_and(|a| day(a) == day(at)) {
        let t = crate::ui::local(at);
        format!("{:02}:{:02}", t.hour, t.minute)
    } else {
        crate::ui::when(at)
    };
    Some(Time {
        read: shown.clone(),
        shown,
    })
}

/// The chevron's place right of a time: empty on a step, so the times line up.
fn tail(mark: Option<El>, k: &Kit) -> El {
    let w = k.ty.ui.size;
    let t = row().w(w).min_w(w);
    match mark {
        Some(m) => t.child(m),
        None => t,
    }
}

/// The font of every time on the tab, `width` wide (0 before it is first laid out): the small one,
/// made smaller where the widest time would not fit on one line beside a phase's chevron.
fn time_font(width: f32, k: &Kit) -> TextStyle {
    let small = k.ty.small;
    let room = width - gutter(k) - k.ty.ui.size - 8.0;
    let by = if width > 0.0 {
        (room / (small.size * WIDEST_TIME)).min(1.0)
    } else {
        1.0
    };
    TextStyle {
        size: small.size * by,
        line_height: small.line_height * by,
        tracking: small.tracking * by,
        features: "'tnum' 1",
        ..small
    }
}

/// A time, on one line always, and the chevron's place. It takes a line of its own where the words
/// leave no room.
fn time_column(time: Time, mark: Option<El>, font: TextStyle, k: &Kit) -> El {
    let mut shown = text(time.shown.clone())
        .font(font)
        .color(k.c.text_faint)
        .align(Align::End);
    if time.read != time.shown {
        shown = shown.label(time.read);
    }
    row().gap(8.0).center_y().child(shown).child(tail(mark, k))
}

/// `words` with their time at the right, on the same baseline.
fn timed(words: El, time: Option<Time>, font: TextStyle, k: &Kit) -> El {
    let r = row()
        .w_full()
        .flex_wrap()
        .justify_end()
        .items_baseline()
        .gap(8.0)
        .child(
            words
                .grow(1.0)
                .flex_basis(k.ty.ui.size * 14.0)
                .shrink_by(1.0),
        );
    match time {
        Some(time) => r.child(time_column(time, None, font, k)),
        None => r.child(tail(None, k)),
    }
}

/// A step's words, in the text colour when `loud`, else quiet.
fn line(words: String, loud: bool, k: &Kit) -> El {
    let ink = if loud { k.c.text_base } else { k.c.text_muted };
    text(words).font(k.ty.ui).color(ink).wrap()
}

/// One step of a phase (console-api.md, "A step"): a routine one quiet; a failure in the text
/// colour with a link to its log; a park in the text colour; a review finding as a card of its
/// severity, file, text and resolution; a role's action with the role's mark and its reason.
fn step(
    e: &Entry,
    time: Option<Time>,
    nav: Option<&Nav>,
    key: String,
    font: TextStyle,
    k: &Kit,
) -> El {
    let words = match e.stand() {
        None => line(e.line(), e.running(), k),
        Some(Stand::Park) => line(e.line(), true, k),
        Some(Stand::Failure) => {
            let mut r = row()
                .items_baseline()
                .gap(8.0)
                .child(line(e.line(), true, k).grow(1.0).min_w(0.0));
            if let Some(run) = e.run {
                r = r.child(
                    text("Log")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .role("link")
                        .label(format!("Log of session {run}"))
                        .on_press(move |st: &mut State| crate::ui::session::open(st, run, None))
                        .key(format!("step-log-{key}")),
                );
            }
            r
        }
        Some(Stand::Finding) => {
            let card = e.finding.clone().unwrap_or(client::Card {
                severity: None,
                file: None,
                text: e.line(),
                resolution: None,
            });
            let mut body = col()
                .gap(4.0)
                .padding(8.0)
                .radius(6.0)
                .border(1.0, k.c.border_muted);
            if card.severity.is_some() || card.file.is_some() {
                let mut head = row().w_full().gap(8.0);
                if let Some(sev) = &card.severity {
                    head = head.child(text(capital(sev)).font(k.ty.ui_medium).color(k.c.text_base));
                }
                if let Some(file) = &card.file {
                    head = head.child(
                        text(file.clone())
                            .font(k.ty.small)
                            .color(k.c.text_muted)
                            .wrap()
                            .grow(1.0)
                            .min_w(0.0),
                    );
                }
                body = body.child(head);
            }
            let resolved = card
                .resolution
                .as_deref()
                .filter(|r| !r.is_empty() && *r != "Open");
            body.child(text(card.text).font(k.ty.ui).color(k.c.text_base).wrap())
                .child(
                    text(resolved.map_or("Open".to_owned(), |r| format!("Resolved: {r}")))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                )
        }
        Some(Stand::Action) => {
            let mut said = col().grow(1.0).min_w(0.0).gap(2.0).child(
                text(format!("{}: {}", home::name(&e.source), e.line()))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap(),
            );
            if let Some(why) = e.reason.as_deref().filter(|r| !r.is_empty()) {
                said = said.child(
                    text(why.to_owned())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                );
            }
            row()
                .items_baseline()
                .gap(8.0)
                .child(channel::mark_of(nav, &e.source, 16.0, k))
                .child(said)
        }
    };
    timed(words, time, font, k).key(format!("step-{key}"))
}
