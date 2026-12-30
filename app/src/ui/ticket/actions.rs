//! Signed hold and close forms for the ticket page. Drafts survive refusals and confirmation;
//! accepted writes reread the page rather than guessing the server's resulting state.

use super::{Read, find};
use crate::client::picture::WriteError;
use crate::client::ticket::{self, Unparked};
use crate::ui::{Screen, State};
use rune::{Cx, El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Kit, RadioGroup, RadioItem, Sheet, SheetDetent, SheetState, TextInput,
};
use serde_json::{Value, json};

#[cfg(test)]
#[path = "../ticket_action_tests.rs"]
mod tests;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Which {
    Hold,
    Close,
    Clear,
    ClearMerge,
}

pub(super) struct Form {
    which: Which,
    selected: String,
    input: TextEdit,
    into: TextEdit,
    candidates: Vec<(String, String)>,
    running: bool,
    reasons: Option<Vec<String>>,
    busy: bool,
    line: Option<String>,
    sheet: SheetState,
}

pub(super) fn open(st: &mut State, at: u64, which: Which) {
    let Some(t) = find(st, at) else { return };
    let Read::Ready(d) = &t.read else { return };
    if !super::picks::allowed(d) {
        return;
    }
    let running = t.runs.as_ref().is_some_and(|runs| {
        runs.iter()
            .any(|r| r.ended_at.is_none() && r.outcome.is_none())
    }) || d.phases.iter().any(|p| p.steps.iter().any(|s| s.running()));
    let mut sheet = SheetState::default();
    drop(sheet.open_at(SheetDetent::Large));
    t.more = false;
    t.actions = Some(Form {
        which,
        selected: if which == Which::Hold {
            "date"
        } else {
            "wont-do"
        }
        .into(),
        input: TextEdit::default(),
        into: TextEdit::default(),
        candidates: Vec::new(),
        running,
        reasons: None,
        busy: false,
        line: None,
        sheet,
    });
    if which == Which::Close {
        let origin = t.origin.clone();
        let id = t.id.clone();
        crate::ui::run(
            st,
            move |fetch| crate::client::tickets::get(fetch, &origin),
            move |st, result, _| {
                if let (Some(t), Ok(tickets)) = (find(st, at), result)
                    && let Some(f) = t.actions.as_mut().filter(|f| f.which == Which::Close)
                {
                    f.candidates = tickets
                        .into_iter()
                        .filter(|t| t.id != id)
                        .map(|t| (t.id, t.title))
                        .collect();
                }
            },
        );
    }
}
fn form(st: &mut State) -> Option<&mut Form> {
    match st.top_mut() {
        Screen::Ticket(t) => t.actions.as_mut(),
        _ => None,
    }
}
fn cancel(st: &mut State) {
    if let Screen::Ticket(t) = st.top_mut() {
        if t.actions.as_ref().is_some_and(|f| f.busy) {
            return;
        }
        t.actions = None;
        let at = t.at;
        super::refresh(st, at);
    }
}
fn save(st: &mut State, confirmed: bool) {
    let at = *st.nav.top();
    let Some(t) = find(st, at) else { return };
    let Some(f) = t.actions.as_mut().filter(|f| !f.busy) else {
        return;
    };
    let (path, body) = match f.which {
        Which::Hold if f.input.text.trim().is_empty() => return,
        Which::Hold if f.selected == "date" => ("hold", json!({"until": f.input.text.trim()})),
        Which::Hold => (
            "hold",
            json!({"merge_only": true, "why": f.input.text.trim()}),
        ),
        Which::Clear => ("hold", json!({"clear": true, "confirm": confirmed})),
        Which::ClearMerge => (
            "hold",
            json!({"clear": true, "merge_only": true, "confirm": confirmed}),
        ),
        Which::Close => {
            if f.selected == "duplicate"
                && (f.into.text.trim().is_empty() || f.into.text.trim() == t.id)
            {
                return;
            }
            let mut body =
                json!({"reason": f.selected, "text": f.input.text, "confirm": confirmed});
            if f.selected == "duplicate" {
                body["into"] = json!(f.into.text.trim());
            }
            ("close", body)
        }
    };
    let (origin, id) = (t.origin.clone(), t.id.clone());
    f.busy = true;
    f.line = None;
    dispatch(st, at, origin, id, path, body, false);
}
fn dispatch(
    st: &mut State,
    at: u64,
    origin: String,
    id: String,
    path: &'static str,
    body: Value,
    again: bool,
) {
    let (o, i, b, signer) = (origin.clone(), id.clone(), body.clone(), st.passkey.clone());
    let started = crate::ui::run(
        st,
        move |f| ticket::owner_action(f, &*signer, &o, &i, path, &b),
        move |st, result, _| {
            if result == Err(WriteError::SignIn) && !again {
                crate::ui::signin::refused(
                    st,
                    Box::new(move |st, signed| {
                        if signed {
                            dispatch(st, at, origin, id, path, body, true);
                        } else {
                            landed(st, at, Err(WriteError::SignIn));
                        }
                    }),
                );
            } else {
                landed(st, at, result);
            }
        },
    );
    if !started {
        landed(st, at, Err(WriteError::NoAnswer));
    }
}
fn landed(st: &mut State, at: u64, result: Result<Unparked, WriteError>) {
    let Some(t) = find(st, at) else { return };
    let Some(f) = t.actions.as_mut() else { return };
    f.busy = false;
    match result {
        Ok(Unparked::Done(_)) => {
            t.actions = None;
            t.epoch += 1;
            super::refresh(st, at);
        }
        Ok(Unparked::Confirm(reasons)) => f.reasons = Some(reasons),
        Err(e) => f.line = Some(e.line()),
    }
}

pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Screen::Ticket(t) = st.top() else { return };
    let Some(f) = &t.actions else { return };
    let title = match f.which {
        Which::Hold => "Hold",
        Which::Close => "Close ticket",
        Which::Clear => "Remove hold",
        Which::ClearMerge => "Remove merge hold",
    };
    let mut body = col().w_full().gap(8.0);
    if matches!(f.which, Which::Hold | Which::Close) {
        let choices: &[(&str, &str, &str)] = if f.which == Which::Hold {
            &[
                ("date", "Don't start until a date", ""),
                (
                    "merge",
                    "Don't merge",
                    "It's built and reviewed, then waits until you remove the hold",
                ),
            ]
        } else {
            &[
                ("wont-do", "Won't do", ""),
                ("duplicate", "Duplicate", "Asks which ticket it repeats"),
                ("split", "Split into other tickets", ""),
                ("abandoned", "Abandoned", ""),
            ]
        };
        let mut group = RadioGroup::new().label(title).hide_label().disabled(f.busy);
        for &(value, label, description) in choices {
            let mut item = RadioItem::new(label, f.selected == value)
                .key(format!("ticket-action-{value}"))
                .label_with(move |font, ink| text(label).font(font).color(ink).wrap().min_w(0.0));
            if !description.is_empty() {
                item = item.description(description);
            }
            group = group.item(item.on_select(move |st: &mut State| {
                if let Some(f) = form(st) {
                    f.selected = value.into();
                    f.reasons = None;
                }
            }));
        }
        body = body.child(group.build(k));
        let label = if f.which == Which::Close {
            "Note (optional)"
        } else if f.selected == "date" {
            "Date (YYYY-MM-DD)"
        } else {
            "Why?"
        };
        body = body
            .child(text(label).font(k.ty.small_medium).color(k.c.text_muted))
            .child(
                TextInput::new(&f.input)
                    .label(label)
                    .width(None)
                    .read_only(f.busy)
                    .selection_color(crate::ui::theme::selection(k))
                    .on_edit_opt(|st: &mut State| form(st).map(|f| &mut f.input))
                    .build(k)
                    .key("ticket-action-input"),
            );
        if f.which == Which::Close && f.selected == "duplicate" {
            body = body
                .child(
                    text("Other ticket")
                        .font(k.ty.small_medium)
                        .color(k.c.text_muted),
                )
                .child(
                    TextInput::new(&f.into)
                        .label("Other ticket")
                        .width(None)
                        .read_only(f.busy)
                        .selection_color(crate::ui::theme::selection(k))
                        .on_edit_opt(|st: &mut State| form(st).map(|f| &mut f.into))
                        .build(k)
                        .key("ticket-action-into"),
                );
            if !f.candidates.is_empty() {
                let mut candidates = RadioGroup::new()
                    .label("Other ticket choices")
                    .hide_label()
                    .disabled(f.busy);
                for (id, title) in f
                    .candidates
                    .iter()
                    .filter(|(id, title)| {
                        let query = f.into.text.trim().to_lowercase();
                        query.is_empty()
                            || id.to_lowercase().contains(&query)
                            || title.to_lowercase().contains(&query)
                    })
                    .take(4)
                {
                    let selected_id = id.clone();
                    let label = format!("{id}: {title}");
                    candidates = candidates.item(
                        RadioItem::new(label.clone(), f.into.text == *id)
                            .label_with(move |font, ink| {
                                text(label).font(font).color(ink).wrap().min_w(0.0)
                            })
                            .key(format!("ticket-action-target-{id}"))
                            .on_select(move |st: &mut State| {
                                if let Some(f) = form(st) {
                                    f.into.text = selected_id.clone();
                                }
                            }),
                    );
                }
                body = body.child(candidates.build(k));
            }
        }
    }
    if f.which == Which::Close && f.running {
        body = body.child(
            col()
                .w_full()
                .padding(10.0)
                .radius(8.0)
                .fill(k.c.warning.bg)
                .child(
                    text("This stops the running build. Its work so far is saved.")
                        .font(k.ty.ui)
                        .color(k.c.warning.fg)
                        .wrap(),
                )
                .key("ticket-action-running"),
        );
    }
    if let Some(reasons) = &f.reasons {
        for reason in reasons {
            body = body.child(
                text(reason.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap(),
            );
        }
    }
    if let Some(line) = &f.line {
        body = body.child(
            text(line.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("ticket-action-line"),
        );
    }
    let invalid = (f.which == Which::Hold && f.input.text.trim().is_empty())
        || (f.which == Which::Close
            && f.selected == "duplicate"
            && (f.into.text.trim().is_empty() || f.into.text.trim() == t.id));
    let label = match f.which {
        Which::Hold => "Hold",
        Which::Close if f.running => "Stop and close",
        Which::Close => "Close ticket",
        _ => "Remove hold",
    };
    let mut footer = row().w_full().flex_wrap().justify_end().gap(8.0).child(
        Button::new("Cancel")
            .disabled(f.busy)
            .on_press(cancel)
            .build(k)
            .key("ticket-action-cancel"),
    );
    if f.reasons.is_none() {
        footer = footer.child(
            Button::new(label)
                .variant(if f.which == Which::Close {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Contrast
                })
                .disabled(f.busy || invalid)
                .on_press(|st: &mut State| save(st, false))
                .build(k)
                .key("ticket-action-save"),
        );
    } else {
        footer = footer.child(
            Button::new("Confirm")
                .variant(if f.which == Which::Close {
                    ButtonVariant::Danger
                } else {
                    ButtonVariant::Contrast
                })
                .disabled(f.busy || invalid)
                .on_press(|st: &mut State| save(st, true))
                .build(k)
                .key("ticket-action-confirm"),
        );
    }
    Sheet::new("ticket-action", &f.sheet)
        .title(title)
        .dialog_width(560.0)
        .desktop_breakpoint(if st.device.phone { f32::MAX } else { 900.0 })
        .close_button(false)
        .grabber(false)
        .outside_dismiss(false)
        .on_close(cancel)
        .child(
            body.max_h(cx.window_size().1 * 0.55)
                .scroll(ScrollSpec::default()),
        )
        .footer(footer)
        .build(k, cx, layer);
}
