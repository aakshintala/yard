//! System's head ⋯ menu, its Pause sheet (console-api.md, System, "The Pause sheet", D-304-1),
//! and the signed pause and resume writes. Resume the console refuses until confirmed asks again
//! with the console's reasons.

use std::sync::Arc;

use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, Menu, MenuItem, TextInput};

use super::State;
use super::system::{self, Read, System, find, find_with_id, shown};
use super::system_page::paused;
use crate::client::picture::WriteError;
use crate::client::system::{self as client, Resumed};

/// The longest reason the endpoint takes, in bytes.
const MOST: usize = 200;

/// The ⋯ button that opens the head's menu.
pub(super) fn trigger(s: &system::System, k: &Kit) -> El {
    let button = super::icons::glyph(&super::icons::MORE, "More")
        .on_press(|st: &mut State| {
            if let Some(s) = find(st) {
                s.menu = !s.menu;
            }
        })
        .build(k)
        .key("system-more");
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
                .selection_color(crate::ui::theme::selection(k))
                .label("Why (optional)")
                .width(None)
                .read_only(acting)
                .on_edit(|st: &mut State| {
                    find(st)
                        .and_then(|s| s.pause.as_mut())
                        .expect("the field is drawn only while the sheet is open")
                })
                .on_action(|st: &mut State, _: &mut Tx| pause(st))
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
                    .on_press(pause)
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

/// What a pause or resume was pressed on: the screen, its console and which press it was.
#[derive(Clone)]
struct Sent {
    screen: u64,
    origin: String,
    write: u64,
}

/// What is sent.
#[derive(Clone)]
enum Write {
    /// The reason, or none.
    Pause(Option<String>),
    /// Whether the owner confirmed what the console asked about.
    Resume(bool),
}

/// The System that `sent` was pressed on, while it is still open, still on that console and not
/// pressed again since: an answer to anything else is not its to act on.
fn pressed<'a>(st: &'a mut State, sent: &Sent) -> Option<&'a mut System> {
    find_with_id(st)
        .filter(|(id, s)| *id == sent.screen && s.origin == sent.origin && s.write == sent.write)
        .map(|(_, s)| s)
}

/// Sends the pause with the sheet's reason, or none when the field is empty.
fn pause(st: &mut State) {
    let Some(s) = find(st) else { return };
    let Some(why) = &s.pause else { return };
    let reason = why.text.trim().to_owned();
    // The sheet's own count is of what is typed, spaces included: past it, Enter sends nothing.
    if s.acting || why.text.len() > MOST {
        return;
    }
    send(
        st,
        Write::Pause(Some(reason).filter(|r| !r.is_empty())),
        None,
    );
}

/// Sends the resume; `confirm` when the owner confirmed what the console asked about.
pub(super) fn resume(st: &mut State, confirm: bool) {
    let Some(s) = find(st) else { return };
    if s.acting {
        return;
    }
    send(st, Write::Resume(confirm), None);
}

/// Sends `what`. `again` is the press it repeats after sign-in: it goes out only while that press
/// is still the page's latest, and not a third time.
fn send(st: &mut State, what: Write, again: Option<Sent>) {
    let sent = match &again {
        Some(sent) => {
            let Some(s) = pressed(st, sent).filter(|s| !s.acting) else {
                return;
            };
            s.acting = true;
            s.note = None;
            s.unanswered = None;
            sent.clone()
        }
        None => {
            let Some((screen, s)) = find_with_id(st) else {
                return;
            };
            s.acting = true;
            s.note = None;
            s.unanswered = None;
            s.write += 1;
            Sent {
                screen,
                origin: s.origin.clone(),
                write: s.write,
            }
        }
    };
    let again = again.is_some();
    let origin = sent.origin.clone();
    let passkey = Arc::clone(&st.passkey);
    let body = what.clone();
    let work = move |fetch: &dyn crate::client::Fetch| match body {
        Write::Pause(reason) => {
            client::pause(fetch, &*passkey, &origin, reason.as_deref()).map(|()| Resumed::Done)
        }
        Write::Resume(confirm) => client::resume(fetch, &*passkey, &origin, confirm),
    };
    let (then, to) = (what.clone(), sent.clone());
    let started = super::run(st, work, move |st, answer, _: &mut Tx| {
        done(st, to, then, answer, again)
    });
    if !started {
        done(st, sent, what, Err(WriteError::NoAnswer), again);
    }
}

/// The answer to `what`, sent as `sent`, came back.
fn done(st: &mut State, sent: Sent, what: Write, answer: Result<Resumed, WriteError>, again: bool) {
    let Some(s) = pressed(st, &sent) else { return };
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
            let then: super::signin::Again = Box::new(move |st, signed| {
                if signed {
                    send(st, what, Some(sent));
                } else if let Some(s) = pressed(st, &sent) {
                    s.note = Some(WriteError::SignIn.line());
                }
            });
            super::signin::refused(st, then);
        }
        // Nothing answered: yardd may have taken it. The read that follows says, and closes the
        // sheet if it did.
        Err(WriteError::NoAnswer) => {
            s.note = Some("Yard did not answer. Checking whether it took this".into());
            s.unanswered = Some(matches!(what, Write::Pause(_)));
            system::refresh(st);
        }
        Err(e) => s.note = Some(e.line()),
    }
}
