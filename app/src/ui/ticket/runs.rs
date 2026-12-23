//! The ticket page's Runs: its session runs, then what its jobs spent (console-api.md, "The ticket
//! page").

use rune::{El, col, row, text};
use rune_kit::Kit;

use super::{Ticket, capital, listed, nothing, section};
use crate::client::ticket::Detail;
use crate::ui::State;

/// The runs, then Spend once a job has run.
pub(super) fn runs(t: &Ticket, d: &Detail, k: &Kit) -> El {
    let mut out = col().w_full().gap(24.0).child(sessions(t, k));
    if let Some(s) = d.spend.as_ref().filter(|s| s.jobs > 0) {
        let words = if s.cost_jobs == 0 {
            format!("{} jobs ran. Their cost was not recorded.", s.jobs)
        } else {
            format!("{} jobs ran; ${:.2} recorded over {} of them.", s.jobs, s.cost_usd, s.cost_jobs)
        };
        out = out.child(section("ticket-spend", "Spend", None, k).child(text(words).font(k.ty.body).color(k.c.text_base).wrap()));
    }
    out
}

/// A row per session run (console-api.md, Sessions; D-327-1 (4)), each opening the run's page.
fn sessions(t: &Ticket, k: &Kit) -> El {
    let Some(runs) = &t.runs else {
        return nothing("Could not read the sessions", k).key("ticket-sessions");
    };
    if runs.is_empty() {
        return nothing("No sessions yet.", k).key("ticket-sessions");
    }
    let mut rows = Vec::new();
    for r in runs {
        let mut name = capital(&r.kind);
        if r.side.as_deref() == Some("review") {
            name.push_str(" review");
        }
        let mut detail = Vec::new();
        if let Some(m) = &r.model {
            detail.push(m.clone());
        }
        if let Some(a) = r.started_at {
            detail.push(crate::ui::when(a));
        }
        detail.push(match r.ended_at {
            Some(at) => format!("ended {}", crate::ui::when(at)),
            None => "running".into(),
        });
        detail.push(format!("{} events", r.events));
        let run = r.id;
        rows.push(
            row()
                .key(format!("session-{}", r.id))
                .w_full()
                .gap(8.0)
                .py(8.0)
                .center_y()
                .role("button")
                .label(name.clone())
                .on_press(move |st: &mut State| crate::ui::session::open(st, run, None))
                .child(text(name).font(k.ty.ui).color(k.c.text_base))
                .child(
                    text(detail.join(" · "))
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(crate::ui::icons::mark(&crate::ui::icons::OPENS, crate::ui::icons::GLYPH, k.c.text_faint)),
        );
    }
    listed("ticket-sessions", rows, k)
}
