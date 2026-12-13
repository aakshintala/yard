//! System's head ⋯ menu, its Pause sheet (console-api.md, System, "The Pause sheet", D-304-1),
//! and the signed pause and resume writes. Resume the console refuses until confirmed asks again
//! with the console's reasons.

use std::sync::Arc;

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, TextInput};

use super::State;
use super::system::{self, Read, find, shown};
use super::system_page::paused;
use crate::client::picture::WriteError;
use crate::client::system::{self as client, Resumed};

/// The longest reason the endpoint takes, in bytes.
const MOST: usize = 200;

/// The ⋯ button that opens the head's menu.
pub(super) fn trigger(s: &system::System, k: &Kit) -> El {
    let button = Button::new("⋯")
        .variant(ButtonVariant::Ghost)
        .on_press(|st: &mut State| {
            if let Some(s) = find(st) {
                s.menu = !s.menu;
            }
        })
        .build(k)
        .key("system-more")
        .label("More");
    Menu::new("system-menu")
        .trigger(button)
        .open(s.menu)
        .build_trigger(k)
}

fn close_menu(st: &mut State) {
    if let Some(s) = find(st) {
        s.menu = false;
    }
}

fn open_sheet(st: &mut State) {
    if let Some(s) = find(st) {
        s.menu = false;
        s.note = None;
        s.pause = Some(TextEdit::default());
    }
}

fn cancel(st: &mut State) {
    if let Some(s) = find(st) {
        s.pause = None;
        s.resume = None;
    }
}

/// The menu, the Pause sheet and the confirm Resume asks for, over System.
pub(super) fn layer(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let Some(s) = shown(st) else { return };
    let Read::Ready(sys) = &s.read else { return };
    if s.menu {
        let item = if paused(sys) {
            MenuItem::new("Resume Yard")
                .key("system-menu-resume")
                .on_select(|st: &mut State| {
                    close_menu(st);
                    resume(st, false);
                })
        } else {
            MenuItem::new("Pause Yard…")
                .key("system-menu-pause")
                .on_select(open_sheet)
        };
        Menu::new("system-menu")
            .open(true)
            .on_close(close_menu)
            .item(item)
            .build_overlay(k, layer);
    }
    if let Some(why) = &s.pause {
        sheet(why, s.acting, s.note.as_deref(), k, width, layer);
    }
    if let Some(reasons) = &s.resume {
        confirm(reasons, s.acting, s.note.as_deref(), k, width, layer);
    }
}

/// The Pause sheet: its line, one "Why (optional)" field of at most 200 bytes, Cancel and Pause.
fn sheet(
    why: &TextEdit,
    acting: bool,
    note: Option<&str>,
    k: &Kit,
    width: f32,
    layer: &mut Vec<El>,
) {
    let over = why.text.len() > MOST;
    let mut field = col()
        .w_full()
        .gap(4.0)
        .child(
            text("Why (optional)")
                .font(k.ty.small_medium)
                .color(k.c.text_muted),
        )
        .child(
            TextInput::new(why)
                .label("Why (optional)")
                .width(None)
                .read_only(acting)
                .on_edit(|st: &mut State| {
                    find(st)
                        .and_then(|s| s.pause.as_mut())
                        .expect("the field is drawn only while the sheet is open")
                })
                .on_action(|st: &mut State, _: &mut Tx| pause(st, false))
                .build(k)
                .key("pause-why"),
        );
    if over {
        field = field.child(
            text("At most 200 bytes")
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .key("pause-over"),
        );
    }
    let mut body = col()
        .w_full()
        .gap(12.0)
        .px(16.0)
        .pb(16.0)
        .child(
            text("Nothing new starts; running jobs finish.")
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .w_full(),
        )
        .child(field);
    if let Some(n) = note {
        body = body.child(
            text(n.to_owned())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .w_full()
                .key("pause-note"),
        );
    }
    body = body.child(
        row()
            .gap(8.0)
            .child(
                Button::new("Cancel")
                    .on_press(cancel)
                    .build(k)
                    .key("pause-cancel"),
            )
            .child(
                Button::new("Pause")
                    .variant(ButtonVariant::Contrast)
                    .disabled(over || acting)
                    .on_press(|st: &mut State| pause(st, false))
                    .build(k)
                    .key("pause-go"),
            ),
    );
    Dialog::new("pause", "Pause Yard")
        .open(true)
        .width(width.min(400.0) - 32.0)
        .fit()
        .close_button(false)
        .click_outside(false)
        .child(body)
        .on_close(cancel)
        .build(k, layer);
}

/// Resume refused until confirmed: the console's reasons, Cancel and "Resume anyway".
fn confirm(
    reasons: &[String],
    acting: bool,
    note: Option<&str>,
    k: &Kit,
    width: f32,
    layer: &mut Vec<El>,
) {
    let mut body = col().w_full().gap(8.0).px(16.0).pb(16.0);
    for (n, r) in reasons.iter().enumerate() {
        body = body.child(
            text(r.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .w_full()
                .key(format!("resume-reason-{n}")),
        );
    }
    if let Some(n) = note {
        body = body.child(
            text(n.to_owned())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .w_full()
                .key("resume-note"),
        );
    }
    body = body.child(
        row()
            .gap(8.0)
            .child(
                Button::new("Cancel")
                    .on_press(cancel)
                    .build(k)
                    .key("resume-cancel"),
            )
            .child(
                Button::new("Resume anyway")
                    .variant(ButtonVariant::Contrast)
                    .disabled(acting)
                    .on_press(|st: &mut State| resume(st, true))
                    .build(k)
                    .key("resume-go"),
            ),
    );
    Dialog::new("resume", "Resume Yard?")
        .open(true)
        .width(width.min(400.0) - 32.0)
        .fit()
        .close_button(false)
        .click_outside(false)
        .child(body)
        .on_close(cancel)
        .build(k, layer);
}

/// Sends the pause with the sheet's reason, or none when the field is empty; `again` when it is
/// the one sent by itself after sign-in, which is not sent a third time.
fn pause(st: &mut State, again: bool) {
    let Some(s) = find(st) else { return };
    let Some(why) = &s.pause else { return };
    let reason = why.text.trim().to_owned();
    // The sheet's own count is of what is typed, spaces included: past it, Enter sends nothing.
    if s.acting || why.text.len() > MOST {
        return;
    }
    s.acting = true;
    s.note = None;
    let origin = s.origin.clone();
    let passkey = Arc::clone(&st.passkey);
    let work = move |fetch: &dyn crate::client::Fetch| {
        client::pause(
            fetch,
            &*passkey,
            &origin,
            Some(reason.as_str()).filter(|r| !r.is_empty()),
        )
    };
    let started = super::run(st, work, move |st, answer, _: &mut Tx| {
        done(st, answer.map(|()| Resumed::Done), again, None)
    });
    if !started {
        done(st, Err(WriteError::NoAnswer), again, None);
    }
}

/// Sends the resume; `confirm` when the owner confirmed what the console asked about.
pub(super) fn resume(st: &mut State, confirm: bool) {
    resume_once(st, confirm, false);
}

fn resume_once(st: &mut State, confirm: bool, again: bool) {
    let Some(s) = find(st) else { return };
    if s.acting {
        return;
    }
    s.acting = true;
    s.note = None;
    let origin = s.origin.clone();
    let passkey = Arc::clone(&st.passkey);
    let work =
        move |fetch: &dyn crate::client::Fetch| client::resume(fetch, &*passkey, &origin, confirm);
    let started = super::run(st, work, move |st, answer, _: &mut Tx| {
        done(st, answer, again, Some(confirm))
    });
    if !started {
        done(st, Err(WriteError::NoAnswer), again, Some(confirm));
    }
}

/// A pause (`resume` None) or a resume came back.
fn done(st: &mut State, answer: Result<Resumed, WriteError>, again: bool, resume: Option<bool>) {
    let Some(s) = find(st) else { return };
    s.acting = false;
    match answer {
        Ok(Resumed::Done) => {
            s.pause = None;
            s.resume = None;
            system::refresh(st);
            super::home::refresh(st);
        }
        Ok(Resumed::Confirm(reasons)) => s.resume = Some(reasons),
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| match (signed, resume) {
                (true, None) => pause(st, true),
                (true, Some(confirm)) => resume_once(st, confirm, true),
                (false, _) => {
                    if let Some(s) = find(st) {
                        s.note = Some(WriteError::SignIn.line());
                    }
                }
            });
            super::signin::refused(st, then);
        }
        Err(e) => s.note = Some(e.line()),
    }
}
