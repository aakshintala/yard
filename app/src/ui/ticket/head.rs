//! The ticket page's head, on every tab: the title, then the status block with Unpark and
//! Answer (console-api.md, "The ticket page").

use rune::{El, TextStyle, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Kit, MarkdownStyle};

use super::{Kind, Ticket, answer, capital, dismiss_warning, known, sheet, stop, toggle_more};
use crate::client::ticket::Detail;
use crate::ui::ticket_sheet::Which;
use crate::ui::{home, links};

/// The time of its newest step: when a park or a run began, or a merge happened.
pub(super) fn latest(d: &Detail) -> Option<i64> {
    d.phases
        .iter()
        .rev()
        .find_map(|p| p.steps.iter().rev().find_map(|s| s.at))
        .or_else(|| d.steps.iter().rev().find_map(|s| s.at))
}

/// A close without a merge, as the service's position names it; an empty reason is valid.
pub(super) fn close_reason(d: &Detail) -> Option<&str> {
    match d.position.as_deref()? {
        "closed" => Some(""),
        position => position.strip_prefix("closed: "),
    }
}

/// The status block's sentence, then its quiet second part: Markdown text (a park's or wait's
/// reason, drawn on its own) and plain words after it.
pub(super) fn status(d: &Detail, taker: &str) -> (String, Option<String>, Option<String>) {
    let position = d.position.clone().unwrap_or_default();
    let since = latest(d).map(crate::ui::when);
    match Kind::of(d) {
        Kind::Parked => {
            let cause = position
                .strip_prefix("parked: ")
                .unwrap_or(&position)
                .trim_end_matches('.');
            let cause = if cause.is_empty() {
                d.park.as_ref().map(|p| p.step.clone()).unwrap_or_default()
            } else {
                cause.to_owned()
            };
            let reason = d.park.as_ref().map(|p| p.reason.trim().to_owned());
            let since = match d.park.as_ref().and_then(|p| p.sweep_wait.as_ref()) {
                Some(sweep) => Some(format!(
                    "Waiting for the sweep at {}. Waiting since {}.",
                    crate::ui::when(sweep.at),
                    crate::ui::when(sweep.since)
                )),
                None => since.map(|s| format!("Since {s}.")),
            };
            (
                format!("Parked for {}: {cause}.", home::name(taker)),
                reason,
                since,
            )
        }
        Kind::Running => {
            let on = d
                .host
                .as_deref()
                .map(|h| format!(" on {h}"))
                .unwrap_or_default();
            (
                format!("{}{on}", capital(&position)),
                d.waiting.as_ref().and_then(|w| {
                    crate::client::system::rental_wait(
                        &w.reason,
                        w.cause.as_deref(),
                        w.host.as_deref(),
                    )
                }),
                since.map(|s| format!("Started {s}")),
            )
        }
        Kind::Done => {
            if let Some(reason) = close_reason(d) {
                let when = d
                    .closed_at
                    .map(crate::ui::when)
                    .map(|a| format!(" {a}"))
                    .unwrap_or_default();
                let reason = if reason.is_empty() {
                    String::new()
                } else {
                    format!(": {reason}")
                };
                return (format!("Closed{when}{reason}"), None, None);
            }
            let rounds = d
                .review
                .as_ref()
                .map_or(d.rounds, |r| r.round.max(d.rounds));
            let at = d.closed_at.or_else(|| latest(d)).map(crate::ui::when);
            let plural = if rounds == 1 { "" } else { "s" };
            let when = at.map(|a| format!(" {a}")).unwrap_or_default();
            (
                format!("Merged{when} after {rounds} review round{plural}."),
                None,
                None,
            )
        }
        Kind::Ready | Kind::Blocked | Kind::Held => {
            let words = if position.is_empty() {
                Kind::of(d).word().to_owned()
            } else {
                capital(&position)
            };
            (
                words,
                d.waiting.as_ref().map(|w| {
                    crate::client::system::rental_wait(
                        &w.reason,
                        w.cause.as_deref(),
                        w.host.as_deref(),
                    )
                    .unwrap_or_else(|| w.reason.clone())
                }),
                None,
            )
        }
    }
}

pub(super) fn head(t: &Ticket, d: &Detail, at: u64, k: &Kit) -> El {
    // 24 point type at 1.2 times its size: body_medium's 21 kept from a 14 point style packs the
    // lines of a wrapped title into 0.875 of the font size.
    let title = TextStyle {
        size: 24.0,
        weight: 650.0,
        ..k.ty.body_medium
    }
    .lh(24.0 * 1.2);
    let mut out = col().w_full().gap(12.0).child(
        text(d.title.clone())
            .font(title)
            .color(k.c.text_base)
            .wrap()
            .key("ticket-title"),
    );
    let kind = Kind::of(d);
    let (sentence, second, after) = status(d, &t.taker);
    let mut words = col().grow(1.0).min_w(120.0).gap(2.0).child(
        text(sentence)
            .font(k.ty.ui_medium)
            .color(k.c.text_base)
            .wrap()
            .key("ticket-status"),
    );
    if let Some(s) = second {
        let quiet = MarkdownStyle::from_kit(k)
            .body_font(k.ty.small)
            .text(k.c.text_muted);
        let s = links::link(&s, &known(t, d));
        let s = crate::ui::tables::build_styled(
            links::drawn(&s),
            &s,
            quiet,
            crate::ui::code::Doc::new(format!("{}-since", t.id)),
            k,
        );
        let s = crate::ui::theme::select_tree(s, k);
        words = words.child(el().key("ticket-since").w_full().min_w(0.0).child(s));
    }
    if let Some(a) = after {
        words = words.child(
            text(a)
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key("ticket-since-at"),
        );
    }
    let mut block = row()
        .key("ticket-block")
        .w_full()
        .flex_wrap()
        .gap(10.0)
        .padding(12.0)
        .radius(8.0);
    block = block.child(kind.mark(k)).child(words);
    if kind == Kind::Parked {
        block = block
            .fill(k.c.warning.bg)
            .border_sides([0.0, 0.0, 0.0, 4.0], k.c.warning.fg)
            .child(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(6.0)
                    .child(
                        Button::new("Unpark")
                            .variant(ButtonVariant::Contrast)
                            .on_press(sheet(at, Which::Unpark))
                            .build(k)
                            .key("ticket-unpark"),
                    )
                    .child(
                        Button::new("Answer")
                            .variant(ButtonVariant::Neutral)
                            .on_press(answer(at))
                            .build(k)
                            .key("ticket-answer"),
                    )
                    .child(
                        crate::ui::icons::glyph(&crate::ui::icons::MORE, "More")
                            .on_press(toggle_more(at))
                            .build(k)
                            .key("ticket-more"),
                    ),
            );
    } else {
        block = block.border(1.0, k.c.border_muted);
        // Stop takes a ticket that holds a live claim (D-1518-1), so only a running one has it.
        if kind == Kind::Running {
            block = block.child(
                Button::new(if t.stopping { "Stopping…" } else { "Stop" })
                    .variant(ButtonVariant::Neutral)
                    .disabled(t.stopping)
                    .on_press(stop(at))
                    .build(k)
                    .key("ticket-stop"),
            );
        }
        if super::picks::allowed(d) {
            block = block.child(
                crate::ui::icons::glyph(&crate::ui::icons::MORE, "More")
                    .on_press(toggle_more(at))
                    .build(k)
                    .key("ticket-more"),
            );
        }
    }
    out = out.child(block);
    if t.more && super::picks::allowed(d) {
        if super::edit::allowed(d) {
            out = out.child(
                Button::new("Edit title and text")
                    .on_press(move |st: &mut crate::ui::State| super::edit::open(st, at))
                    .build(k)
                    .key("ticket-edit"),
            );
        }
        out = out
            .child(
                Button::new("Hold")
                    .on_press(move |st: &mut crate::ui::State| {
                        super::actions::open(st, at, super::actions::Which::Hold)
                    })
                    .build(k)
                    .key("ticket-hold"),
            )
            .child(el().w_full().h(1.0).fill(k.c.border_muted))
            .child(
                Button::new("Close ticket")
                    .variant(ButtonVariant::Danger)
                    .on_press(move |st: &mut crate::ui::State| {
                        super::actions::open(st, at, super::actions::Which::Close)
                    })
                    .build(k)
                    .key("ticket-close-action"),
            );
    }
    if super::picks::allowed(d)
        && (kind == Kind::Held || d.hold.is_some() || !d.holds.is_empty() || !d.external.is_empty())
    {
        out = out.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(8.0)
                .center_y()
                .child(text("Start hold").font(k.ty.small).color(k.c.text_muted))
                .child(
                    Button::new("Remove hold")
                        .on_press(move |st: &mut crate::ui::State| {
                            super::actions::open(st, at, super::actions::Which::Clear)
                        })
                        .build(k)
                        .key("ticket-clear-hold"),
                ),
        );
    }
    if let Some(hold) = d.merge_hold.as_ref().filter(|_| super::picks::allowed(d)) {
        let why = hold
            .get("why")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let label = if why.is_empty() {
            "Don't merge".to_owned()
        } else {
            format!("Don't merge: {why}")
        };
        out = out.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(8.0)
                .center_y()
                .child(text(label).font(k.ty.small).color(k.c.text_muted).wrap())
                .child(
                    Button::new("Remove hold")
                        .on_press(move |st: &mut crate::ui::State| {
                            super::actions::open(st, at, super::actions::Which::ClearMerge)
                        })
                        .build(k)
                        .label("Remove merge hold")
                        .key("ticket-clear-merge-hold"),
                ),
        );
    }
    if t.more && kind == Kind::Parked {
        out = out.child(
            row()
                .key("ticket-move")
                .w_full()
                .px(12.0)
                .py(8.0)
                .role("button")
                .label("Move to a role")
                .on_press(sheet(at, Which::Move))
                .child(text("Move to a role").font(k.ty.ui).color(k.c.text_base)),
        );
    }
    if let Some(l) = &t.line {
        out = out.child(
            text(l.clone())
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key("ticket-line"),
        );
    }
    // The console's warning on an accepted Stop: one line, in its words, with a close button.
    if let Some(w) = &t.warning {
        out = out.child(
            row()
                .key("ticket-warning")
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(w.clone())
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    crate::ui::icons::glyph(&crate::ui::icons::CLOSE, "Close")
                        .on_press(dismiss_warning(at))
                        .build(k)
                        .key("ticket-warning-close"),
                ),
        );
    }
    out
}
