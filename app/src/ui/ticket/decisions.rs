//! The ticket page's Decisions: the rulings on the ticket, then its threads (console-api.md, "The
//! ticket page").

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::{Ticket, capital, known, listed, nothing, prose_in, section, toggle_asked};
use crate::client::ticket::Detail;
use crate::ui::{State, home, thread};

/// Each ruling with who gave it and when, and the question it answers behind a control, then the threads that name the ticket.
pub(super) fn decisions(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    let mut out = col().w_full().gap(24.0);
    if d.decisions.is_empty() && d.threads.is_empty() {
        return out.child(nothing("No decisions or threads yet.", k));
    }
    let known = known(t, d);
    if !d.decisions.is_empty() {
        let rows = d.decisions.iter().map(|dec| {
            let mut by = Vec::new();
            if let Some(r) = &dec.decided_by {
                by.push(format!("decided by {}", home::name(r)));
            }
            if let Some(at) = dec.at {
                by.push(crate::ui::when(at));
            }
            if let Some(r) = &dec.ratified_by {
                by.push(format!("ratified by {}", home::name(r)));
            }
            if let Some(r) = &dec.replaced_by {
                by.push(format!("replaced by {r}"));
            }
            let ink = if dec.replaced_by.is_some() {
                k.c.text_muted
            } else {
                k.c.text_base
            };
            let one = col()
                .key(format!("decision-{}", dec.id))
                .w_full()
                .py(10.0)
                .gap(2.0)
                .child(text(dec.id.clone()).font(k.ty.ui_medium).color(ink).wrap())
                .child(prose_in(
                    format!("{}-decision-{}", t.id, dec.id),
                    &dec.text,
                    &known,
                    ink,
                    k,
                ))
                .child(
                    text(capital(&by.join(" · ")))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                );
            let Some(asked) = dec.asked.as_deref().filter(|a| !a.trim().is_empty()) else {
                return one;
            };
            let open = t.asked.contains(&dec.id);
            let one = one.child(ask(&dec.id, open, at, k));
            if !open {
                return one;
            }
            one.child(
                prose_in(
                    format!("{}-asked-{}", t.id, dec.id),
                    asked,
                    &known,
                    k.c.text_base,
                    k,
                )
                .key(format!("decision-asked-{}", dec.id)),
            )
        });
        out = out.child(listed("ticket-decisions", rows.collect(), k));
    }
    if !d.threads.is_empty() {
        let rows = d.threads.iter().map(|th| {
            let (origin, topic, title) = (t.origin.clone(), th.topic as u64, th.title.clone());
            text(th.title.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .w_full()
                .py(6.0)
                .role("link")
                .label(th.title.clone())
                .on_press(move |st: &mut State| {
                    crate::ui::places::route(st, topic, |st| {
                        thread::open(st, origin.clone(), topic, title.clone())
                    })
                })
                .key(format!("ticket-thread-{}", th.topic))
        });
        out = out.child(section("ticket-threads", "Threads", None, k).child(listed(
            "ticket-thread-list",
            rows.collect(),
            k,
        )));
    }
    out
}

/// "Show the question": the control that opens the words asked, in place under the ruling.
fn ask(id: &str, open: bool, at: u64, k: &Kit) -> El {
    let name = if open {
        "Hide the question"
    } else {
        "Show the question"
    };
    row()
        .key(format!("decision-ask-{id}"))
        .min_h(32.0)
        .gap(6.0)
        .center_y()
        .role("button")
        .label(name)
        .expanded(open)
        .on_press(toggle_asked(at, id.to_owned()))
        .child(text(name).font(k.ty.small).color(k.c.text_base).wrap())
        .child(crate::ui::icons::fold(
            open,
            k.ty.small.size,
            k.c.text_faint,
        ))
}
