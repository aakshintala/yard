//! The ticket's revision-checked title and Markdown editor. A refusal or conflict keeps the
//! draft; only an accepted write closes it and rereads the page. No optimistic page changes.

use rune::{Cx, El, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Sheet, SheetDetent, SheetState, TextArea, TextInput};

use super::{Kind, Read, find};
use crate::client::picture::WriteError;
use crate::client::ticket::Detail;
use crate::client::ticket_edit::{self as client, Edit, Edited};
use crate::ui::{Screen, State};

pub(super) struct Editor {
    pub(super) title: TextEdit,
    pub(super) body: TextEdit,
    original_title: String,
    original_body: String,
    revision: i64,
    running: bool,
    reasons: Vec<String>,
    stale: Option<(i64, String, String)>,
    pub(super) busy: bool,
    line: Option<String>,
    sheet: SheetState,
}

fn field(text: String) -> TextEdit {
    let mut field = TextEdit::default();
    field.text = text;
    field
}

pub(super) fn allowed(d: &Detail) -> bool {
    d.body.is_some() && d.revision.is_some() && d.closed_at.is_none() && Kind::of(d) != Kind::Done
}

pub(super) fn open(st: &mut State, at: u64) {
    let Some(t) = find(st, at) else { return };
    let Read::Ready(d) = &t.read else { return };
    if !allowed(d) {
        return;
    }
    let body = d.body.clone().unwrap_or_default();
    let mut sheet = SheetState::default();
    drop(sheet.open_at(SheetDetent::Large));
    t.more = false;
    t.edit = Some(Editor {
        title: field(d.title.clone()),
        body: field(body.clone()),
        original_title: d.title.clone(),
        original_body: body,
        revision: d.revision.unwrap_or(1),
        running: t.runs.as_ref().is_some_and(|runs| {
            runs.iter()
                .any(|run| run.ended_at.is_none() && run.outcome.is_none())
        }) || d
            .phases
            .iter()
            .any(|phase| phase.steps.iter().any(|step| step.running())),
        reasons: Vec::new(),
        stale: None,
        busy: false,
        line: None,
        sheet,
    });
}

fn editor(st: &mut State) -> Option<&mut Editor> {
    match st.top_mut() {
        Screen::Ticket(t) => t.edit.as_mut(),
        _ => None,
    }
}

fn cancel(st: &mut State) {
    if let Screen::Ticket(t) = st.top_mut() {
        if t.edit.as_ref().is_some_and(|e| e.busy) {
            return;
        }
        t.edit = None;
        let at = t.at;
        super::refresh(st, at);
    }
}

fn save(st: &mut State) {
    let at = *st.nav.top();
    let Some(t) = find(st, at) else { return };
    let Some(e) = t.edit.as_mut().filter(|e| !e.busy) else {
        return;
    };
    let revision = e.stale.as_ref().map_or(e.revision, |s| s.0);
    let edit = Edit {
        at: revision,
        title: (e.title.text != e.original_title).then(|| e.title.text.clone()),
        body: (e.body.text != e.original_body).then(|| e.body.text.clone()),
        running: e.running,
    };
    if edit.title.is_none() && edit.body.is_none() {
        return;
    }
    let (origin, ticket) = (t.origin.clone(), t.id.clone());
    e.busy = true;
    e.line = None;
    dispatch(st, at, origin, ticket, edit, false);
}

fn dispatch(st: &mut State, at: u64, origin: String, ticket: String, edit: Edit, again: bool) {
    let (o, id, request) = (origin.clone(), ticket.clone(), edit.clone());
    let started = crate::ui::run(
        st,
        move |f| client::send(f, &o, &id, &request),
        move |st, result, _| {
            if result == Err(WriteError::SignIn) && !again {
                crate::ui::signin::refused(
                    st,
                    Box::new(move |st, signed| {
                        if signed {
                            dispatch(st, at, origin, ticket, edit, true);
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

fn landed(st: &mut State, at: u64, result: Result<Edited, WriteError>) {
    let Some(t) = find(st, at) else { return };
    let Some(e) = t.edit.as_mut() else { return };
    e.busy = false;
    match result {
        Ok(Edited::Done) => {
            t.edit = None;
            t.epoch += 1;
            super::refresh(st, at);
        }
        Ok(Edited::Confirm(reasons)) => {
            e.running = true;
            e.reasons = reasons;
        }
        Ok(Edited::Stale {
            revision,
            title,
            body,
        }) => {
            e.stale = Some((revision, title, body));
        }
        Err(error) => e.line = Some(error.line()),
    }
}

/// Rebase the fields to the conflict's server text only on the owner's explicit choice.
fn see_new(st: &mut State) {
    let Some(e) = editor(st).filter(|e| !e.busy) else {
        return;
    };
    let Some((revision, title, body)) = e.stale.take() else {
        return;
    };
    e.revision = revision;
    e.original_title = title.clone();
    e.original_body = body.clone();
    e.title = field(title);
    e.body = field(body);
    e.line = None;
}

pub(in crate::ui) fn layer(st: &State, k: &Kit, cx: &Cx<State>, layer: &mut Vec<El>) {
    let Screen::Ticket(t) = st.top() else { return };
    let Some(e) = &t.edit else { return };
    let label = |s: &str| {
        text(s.to_owned())
            .font(k.ty.small_medium)
            .color(k.c.text_muted)
            .wrap()
    };
    let mut body = col()
        .w_full()
        .gap(8.0)
        .child(label("Title"))
        .child(
            TextInput::new(&e.title)
                .label("Title")
                .width(None)
                .selection_color(crate::ui::theme::selection(k))
                .read_only(e.busy)
                .on_edit_opt(|st: &mut State| editor(st).map(|e| &mut e.title))
                .build(k)
                .key("ticket-edit-title"),
        )
        .child(label("Text"))
        .child(
            TextArea::new(&e.body)
                .label("Text")
                .width(None)
                .rows(6)
                .max_height(180.0)
                .selection_color(crate::ui::theme::selection(k))
                .read_only(e.busy)
                .on_edit_opt(|st: &mut State| editor(st).map(|e| &mut e.body))
                .build(k)
                .key("ticket-edit-body"),
        );
    if e.running {
        body = body.child(
            col()
                .w_full()
                .padding(10.0)
                .radius(8.0)
                .fill(k.c.warning.bg)
                .child(
                    text("A build is running and keeps the old text.")
                        .font(k.ty.ui)
                        .color(k.c.warning.fg)
                        .wrap(),
                )
                .key("ticket-edit-running"),
        );
    }
    for reason in &e.reasons {
        body = body.child(
            text(reason.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap(),
        );
    }
    if e.stale.is_some() {
        body = body
            .child(
                text("The ticket changed since it was opened.")
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap()
                    .key("ticket-edit-stale"),
            )
            .child(
                Button::new("See the new text")
                    .disabled(e.busy)
                    .on_press(see_new)
                    .build(k)
                    .key("ticket-edit-see-new"),
            );
    }
    if let Some(line) = &e.line {
        body = body.child(
            text(line.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("ticket-edit-line"),
        );
    }
    let changed = e.title.text != e.original_title || e.body.text != e.original_body;
    let save_label = if e.stale.is_some() {
        "Save mine anyway"
    } else if e.running {
        "Save anyway"
    } else {
        "Save"
    };
    let footer = row()
        .w_full()
        .flex_wrap()
        .justify_end()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .disabled(e.busy)
                .on_press(cancel)
                .build(k)
                .key("ticket-edit-cancel"),
        )
        .child(
            Button::new(save_label)
                .variant(ButtonVariant::Contrast)
                .disabled(e.busy || !changed)
                .on_press(save)
                .build(k)
                .key("ticket-edit-save"),
        );
    Sheet::new("ticket-edit", &e.sheet)
        .title("Edit ticket")
        .dialog_width(560.0)
        .desktop_breakpoint(if st.device.phone { f32::MAX } else { 900.0 })
        .close_button(false)
        .grabber(false)
        .outside_dismiss(false)
        .on_close(cancel)
        .child(body)
        .footer(footer)
        .build(k, cx, layer);
}

#[cfg(test)]
#[path = "../ticket_edit_tests.rs"]
mod tests;
