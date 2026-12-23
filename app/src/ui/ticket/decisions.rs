//! The ticket page's Decisions: the rulings on the ticket, then its threads (console-api.md, "The
//! ticket page").

use rune::{El, col, text};
use rune_kit::Kit;

use super::{Ticket, capital, known, listed, nothing, prose_in, section};
use crate::client::ticket::Detail;
use crate::ui::{State, home, thread};

/// Each ruling with who gave it, then the threads that name the ticket.
pub(super) fn decisions(t: &Ticket, d: &Detail, k: &Kit) -> El {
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
            if let Some(r) = &dec.ratified_by {
                by.push(format!("ratified by {}", home::name(r)));
            }
            if let Some(r) = &dec.replaced_by {
                by.push(format!("replaced by {r}"));
            }
            let ink = if dec.replaced_by.is_some() { k.c.text_muted } else { k.c.text_base };
            col()
                .key(format!("decision-{}", dec.id))
                .w_full()
                .py(10.0)
                .gap(2.0)
                .child(text(dec.id.clone()).font(k.ty.ui_medium).color(ink).wrap())
                .child(prose_in(&dec.text, &known, ink, k))
                .child(text(capital(&by.join(", "))).font(k.ty.small).color(k.c.text_muted).wrap())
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
                    crate::ui::places::route(st, topic, |st| thread::open(st, origin.clone(), topic, title.clone()))
                })
                .key(format!("ticket-thread-{}", th.topic))
        });
        out = out.child(section("ticket-threads", "Threads", None, k).child(listed("ticket-thread-list", rows.collect(), k)));
    }
    out
}
