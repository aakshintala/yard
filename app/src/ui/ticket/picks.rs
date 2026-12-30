//! Pickers for a ticket's own priority, milestone and labels. Drafts survive refusals and the
//! accepted value is read back from the server rather than applied optimistically.

use super::{Kind, Read, find};
use crate::client::{
    Method,
    picture::{self, WriteError},
    ticket::Detail,
};
use crate::ui::{Screen, State};
use rune::{Cx, El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{
    Button, ButtonVariant, Checkbox, Kit, RadioGroup, RadioItem, Sheet, SheetDetent, SheetState,
    TextInput,
};
use serde_json::{Value, json};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Which {
    Priority,
    Milestone,
    Labels,
}

pub(super) struct Picker {
    which: Which,
    selected: String,
    options: Vec<String>,
    original: Vec<String>,
    labels: Vec<String>,
    input: TextEdit,
    busy: bool,
    line: Option<String>,
    sheet: SheetState,
}

pub(super) fn allowed(d: &Detail) -> bool {
    d.body.is_some() && d.closed_at.is_none() && Kind::of(d) != Kind::Done
}

pub(super) fn open(st: &mut State, at: u64, which: Which) {
    let Some(t) = find(st, at) else { return };
    let Read::Ready(d) = &t.read else { return };
    if !allowed(d) {
        return;
    }
    let mut input = TextEdit::default();
    if which == Which::Priority && d.priority.as_deref() == Some("urgent") {
        input.text = d.priority_why.clone().unwrap_or_default();
    }
    let selected = match which {
        Which::Priority => d.priority.clone().unwrap_or_else(|| "normal".into()),
        Which::Milestone => d.milestone().unwrap_or_default(),
        Which::Labels => String::new(),
    };
    let mut options = match which {
        Which::Priority => vec!["urgent".into(), "normal".into(), "low".into()],
        Which::Milestone => d.repo_milestones.clone(),
        Which::Labels => d.repo_labels.clone(),
    };
    if which == Which::Labels {
        for label in &d.labels {
            if !options.contains(label) {
                options.push(label.clone());
            }
        }
    }
    let mut sheet = SheetState::default();
    drop(sheet.open_at(SheetDetent::Large));
    t.picks = Some(Picker {
        which,
        selected,
        options,
        original: d.labels.clone(),
        labels: d.labels.clone(),
        input,
        busy: false,
        line: None,
        sheet,
    });
}

fn picker(st: &mut State) -> Option<&mut Picker> {
    match st.top_mut() {
        Screen::Ticket(t) => t.picks.as_mut(),
        _ => None,
    }
}
fn cancel(st: &mut State) {
    if let Screen::Ticket(t) = st.top_mut() {
        if t.picks.as_ref().is_some_and(|p| p.busy) {
            return;
        }
        t.picks = None;
        let at = t.at;
        super::refresh(st, at);
    }
}
fn save(st: &mut State) {
    let at = *st.nav.top();
    let Some(t) = find(st, at) else { return };
    let Some(p) = t.picks.as_mut().filter(|p| !p.busy) else {
        return;
    };
    let (path, body) = match p.which {
        Which::Priority => {
            if p.selected == "urgent" && p.input.text.trim().is_empty() {
                return;
            }
            (
                "priority",
                if p.selected == "urgent" {
                    json!({"level":p.selected,"why":p.input.text})
                } else {
                    json!({"level":p.selected})
                },
            )
        }
        Which::Milestone => (
            "milestone",
            json!({"milestone": if p.selected.is_empty() { None } else { Some(&p.selected) }}),
        ),
        Which::Labels => {
            let mut labels = p.labels.clone();
            let new = p.input.text.trim();
            if !new.is_empty() && !labels.iter().any(|l| l == new) {
                labels.push(new.to_owned());
            }
            let add: Vec<_> = labels.iter().filter(|l| !p.original.contains(l)).collect();
            let remove: Vec<_> = p.original.iter().filter(|l| !labels.contains(l)).collect();
            ("labels", json!({"add":add,"remove":remove}))
        }
    };
    let (origin, id) = (t.origin.clone(), t.id.clone());
    p.busy = true;
    p.line = None;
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
    let (o, i, b) = (origin.clone(), id.clone(), body.clone());
    let started = crate::ui::run(
        st,
        move |f| {
            picture::write(
                f,
                Method::Json,
                &format!("{o}/api/tickets/{i}/{path}"),
                b.to_string().as_bytes(),
            )
            .map(|_| ())
        },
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
fn landed(st: &mut State, at: u64, result: Result<(), WriteError>) {
    let Some(t) = find(st, at) else { return };
    let Some(p) = t.picks.as_mut() else { return };
    p.busy = false;
    match result {
        Ok(()) => {
            t.picks = None;
            t.epoch += 1;
            super::refresh(st, at);
        }
        Err(e) => p.line = Some(e.line()),
    }
}

pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Screen::Ticket(t) = st.top() else { return };
    let Some(p) = &t.picks else { return };
    let title = match p.which {
        Which::Priority => "Priority",
        Which::Milestone => "Milestone",
        Which::Labels => "Labels",
    };
    let mut body = col().w_full().gap(8.0);
    if p.which == Which::Labels {
        for label in &p.options {
            let name = label.clone();
            let toggle = Checkbox::new(p.labels.contains(label))
                .disabled(p.busy)
                .on_toggle(move |st: &mut State| {
                    if let Some(p) = picker(st) {
                        if let Some(i) = p.labels.iter().position(|l| l == &name) {
                            p.labels.remove(i);
                        } else {
                            p.labels.push(name.clone());
                        }
                    }
                });
            body = body.child(
                crate::ui::check(toggle, label.clone(), k)
                    .key(format!("ticket-pick-label-{label}")),
            );
        }
    } else {
        let mut group = RadioGroup::new().label(title).hide_label().disabled(p.busy);
        let options = if p.which == Which::Milestone {
            std::iter::once(String::new())
                .chain(p.options.clone())
                .collect::<Vec<_>>()
        } else {
            p.options.clone()
        };
        for value in options {
            let name = match value.as_str() {
                "" => "None".into(),
                "urgent" => "Urgent".into(),
                "normal" => "Normal".into(),
                "low" => "Low".into(),
                _ => value.clone(),
            };
            let selected = p.selected == value;
            let key = format!(
                "ticket-pick-option-{}",
                if value.is_empty() { "none" } else { &value }
            );
            let mut item = RadioItem::new(name, selected).key(key);
            if p.which == Which::Priority {
                item = match value.as_str() {
                    "urgent" => item.description("Goes to the front of the queue"),
                    "low" => item.description("Goes behind the rest"),
                    _ => item,
                };
            }
            group = group.item(item.on_select(move |st: &mut State| {
                if let Some(p) = picker(st) {
                    p.selected = value.clone();
                }
            }));
        }
        body = body.child(group.build(k));
    }
    if p.which == Which::Labels || (p.which == Which::Priority && p.selected == "urgent") {
        let label = if p.which == Which::Labels {
            "New label"
        } else {
            "Why is it urgent?"
        };
        body = body
            .child(text(label).font(k.ty.small_medium).color(k.c.text_muted))
            .child(
                TextInput::new(&p.input)
                    .label(label)
                    .width(None)
                    .read_only(p.busy)
                    .selection_color(crate::ui::theme::selection(k))
                    .on_edit_opt(|st: &mut State| picker(st).map(|p| &mut p.input))
                    .build(k)
                    .key("ticket-pick-input"),
            );
    }
    if let Some(line) = &p.line {
        body = body.child(
            text(line.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("ticket-pick-line"),
        );
    }
    let invalid =
        p.which == Which::Priority && p.selected == "urgent" && p.input.text.trim().is_empty();
    let footer = row()
        .w_full()
        .flex_wrap()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .disabled(p.busy)
                .on_press(cancel)
                .build(k)
                .key("ticket-pick-cancel"),
        )
        .child(
            Button::new("Save")
                .variant(ButtonVariant::Contrast)
                .disabled(p.busy || invalid)
                .on_press(save)
                .build(k)
                .key("ticket-pick-save"),
        );
    Sheet::new("ticket-pick", &p.sheet)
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

#[cfg(test)]
#[path = "../ticket_pick_tests.rs"]
mod tests;
