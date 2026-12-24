//! The ticket page's Activity: its phases and their steps (console-api.md, "The ticket page").

use rune::{El, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::{Ticket, capital, expand_all, listed, nothing, toggle_phase};
use crate::client::nav::Nav;
use crate::client::ticket::{self as client, Detail, Entry, Stand};
use crate::ui::{State, channel, home, icons};

/// Activity: the phases newest first, each open as the page keeps it, with "Expand all". An open
/// phase's steps are oldest first. A read with no phases shows its steps as one list, a failed step
/// standing out.
pub(super) fn activity(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    let mut s = col().key("ticket-activity").w_full().gap(8.0);
    if d.phases.is_empty() {
        if d.steps.is_empty() {
            return s.child(nothing("No activity yet.", k));
        }
        for step in &d.steps {
            s = s.child(line(step.at, step.text.clone(), step.state == "bad", k));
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
        let (glyph, ink) = match p.state.as_str() {
            "now" => (&icons::RUNNING, k.c.text_base),
            "parked" => (&icons::DOT, k.c.warning.fg),
            _ => (&icons::CHECK, k.c.text_muted),
        };
        let span = match (p.from, p.to) {
            (Some(f), Some(t)) => format!("{} – {}", crate::ui::when(f), crate::ui::when(t)),
            (Some(f), None) => crate::ui::when(f),
            _ => String::new(),
        };
        let head = row()
                .key(format!("phase-{i}"))
                .w_full()
                .gap(8.0)
                .py(10.0)
                .center_y()
                .role("button")
                .label(p.name.clone())
                .expanded(open)
                .on_press(toggle_phase(at, i))
                .child(rune::icon(glyph, k.ty.ui.size).color(ink).label(p.state.clone()))
                .child(text(p.name.clone()).font(k.ty.ui_medium).color(k.c.text_base))
                .child(
                    text(p.outcome.clone().unwrap_or_default())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(text(span).font(k.ty.small).color(k.c.text_faint).wrap().min_w(0.0))
                .child(crate::ui::icons::fold(open, k.ty.ui.size, k.c.text_faint));
        let mut phase = col().w_full().child(head);
        if open {
            let mut steps = col().key(format!("phase-{i}-steps")).w_full().pl(24.0).pb(12.0).gap(6.0);
            for (j, e) in p.steps.iter().enumerate() {
                steps = steps.child(step(e, t.nav.as_ref(), format!("{i}-{j}"), k));
            }
            phase = phase.child(steps);
        }
        rows.push(phase);
    }
    s.child(listed("ticket-phases", rows, k))
}

/// A step's line: its time, then its words in the text colour when `loud`, else quiet.
pub(super) fn line(at: Option<i64>, words: String, loud: bool, k: &Kit) -> El {
    let ink = if loud { k.c.text_base } else { k.c.text_muted };
    let mut r = row().w_full().gap(8.0);
    if let Some(a) = at {
        r = r.child(text(crate::ui::when(a)).font(k.ty.small).color(k.c.text_faint));
    }
    r.child(text(words).font(k.ty.ui).color(ink).wrap().grow(1.0).min_w(0.0))
}

/// One step of a phase (console-api.md, "A step"): a routine one quiet; a failure in the text
/// colour with a link to its log; a park in the text colour; a review finding as a card of its
/// severity, file, text and resolution; a role's action with the role's mark and its reason.
pub(super) fn step(e: &Entry, nav: Option<&Nav>, key: String, k: &Kit) -> El {
    match e.stand() {
        None => line(e.at, e.line(), e.running(), k),
        Some(Stand::Park) => line(e.at, e.line(), true, k),
        Some(Stand::Failure) => {
            let mut r = line(e.at, e.line(), true, k);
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
            r.key(format!("step-{key}"))
        }
        Some(Stand::Finding) => {
            let card = e.finding.clone().unwrap_or(client::Card {
                severity: None,
                file: None,
                text: e.line(),
                resolution: None,
            });
            let mut head = row().w_full().gap(8.0);
            if let Some(sev) = &card.severity {
                head = head.child(text(capital(sev)).font(k.ty.ui_medium).color(k.c.text_base));
            }
            if let Some(file) = &card.file {
                head = head.child(text(file.clone()).font(k.ty.small).color(k.c.text_muted).wrap().grow(1.0).min_w(0.0));
            }
            let resolved = card.resolution.as_deref().filter(|r| !r.is_empty());
            col()
                .key(format!("step-{key}"))
                .w_full()
                .gap(4.0)
                .padding(8.0)
                .radius(6.0)
                .border(1.0, k.c.border_muted)
                .child(head)
                .child(text(card.text).font(k.ty.ui).color(k.c.text_base).wrap())
                .child(
                    text(resolved.map_or("Open".to_owned(), |r| format!("Resolved: {r}")))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                )
        }
        Some(Stand::Action) => {
            let mut words = col().grow(1.0).min_w(0.0).gap(2.0).child(
                text(format!("{}: {}", home::name(&e.source), e.line()))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap(),
            );
            if let Some(why) = e.reason.as_deref().filter(|r| !r.is_empty()) {
                words = words.child(text(why.to_owned()).font(k.ty.small).color(k.c.text_muted).wrap());
            }
            let mut r = row().key(format!("step-{key}")).w_full().gap(8.0);
            if let Some(a) = e.at {
                r = r.child(text(crate::ui::when(a)).font(k.ty.small).color(k.c.text_faint));
            }
            r.child(channel::mark_of(nav, &e.source, 16.0, k)).child(words)
        }
    }
}
