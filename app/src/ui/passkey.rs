//! One passkey (console-api.md Amendment (13)): renamed, or removed unless it is the last one.
//! It is addressed by its row id, never by its label (D-326-3).

use rune::{El, TextEdit, col, row};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::settings::{self, note};
use super::{Device, Screen, State};
use crate::client::picture::WriteError;
use crate::client::settings as client;
use crate::client::system;

pub(crate) struct Passkey {
    pub(crate) id: i64,
    pub(crate) label: TextEdit,
    /// The owner's only passkey, which cannot be removed.
    pub(crate) only: bool,
    pub(crate) busy: bool,
    pub(crate) line: Option<String>,
}

impl Passkey {
    pub(crate) fn new(p: &system::Passkey, only: bool) -> Passkey {
        Passkey {
            id: p.id,
            label: TextEdit::new(p.label.clone()),
            only,
            busy: false,
            line: None,
        }
    }
}

fn find(st: &mut State) -> Option<&mut Passkey> {
    match st.top_mut() {
        Screen::Passkey(p) => Some(p),
        _ => None,
    }
}

fn rename(st: &mut State) {
    let Some(p) = find(st).filter(|p| !p.busy) else {
        return;
    };
    let (id, label) = (p.id, p.label.text.trim().to_owned());
    p.busy = true;
    settings::send(st, move |f, o| client::rename(f, o, id, &label), landed);
}

fn remove(st: &mut State) {
    let Some(p) = find(st).filter(|p| !p.busy && !p.only) else {
        return;
    };
    let id = p.id;
    p.busy = true;
    settings::send(st, move |f, o| client::remove(f, o, id), landed);
}

fn landed(screen: &mut Screen, answer: Result<String, WriteError>) {
    if let Screen::Passkey(p) = screen {
        p.busy = false;
        p.line = Some(settings::said(answer, "Done"));
    }
}

pub(crate) fn view(p: &Passkey, k: &Kit, back: bool, device: &Device) -> El {
    let label = TextInput::new(&p.label).selection_color(crate::ui::theme::selection(k))
        .label("Name")
        .width(None)
        .read_only(p.busy)
        .on_edit_opt(|st: &mut State| match st.top_mut() {
            Screen::Passkey(p) => Some(&mut p.label),
            // Rune may ask after the screen has gone (t-1177): the event is dropped.
            _ => None,
        })
        .build(k)
        .key("passkey-label");
    let mut body = col()
        .w_full()
        .px(16.0)
        .pt(8.0)
        .gap(8.0)
        .child(label)
        .child(
            row()
                .gap(8.0)
                .child(
                    Button::new("Rename")
                        .variant(ButtonVariant::Contrast)
                        .disabled(p.busy)
                        .on_press(rename)
                        .build(k)
                        .key("passkey-rename"),
                )
                .child(
                    Button::new("Remove")
                        .variant(ButtonVariant::Danger)
                        .disabled(p.busy || p.only)
                        .on_press(remove)
                        .build(k)
                        .key("passkey-remove"),
                ),
        );
    if p.only {
        body = body.child(note("Your only passkey cannot be removed", k));
    } else {
        body = body.child(note("Other devices may need Yard opened once to get notifications again.", k));
    }
    let mut out = col()
        .key("passkey")
        .w_full()
        .h_full()
        .child(settings::head("Passkey", back, k))
        .child(super::settings::column(body, k, device));
    if let Some(l) = &p.line {
        out = out.child(super::settings::column(note(l.clone(), k).w_full().key("passkey-line"), k, device));
    }
    out
}
