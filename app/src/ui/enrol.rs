//! The "Enrol with a code" sheet (app.md, Sign-in): the owner runs `yard owner enroll` on the
//! host and types the code it prints, and the app makes a passkey with it, as the console's enrol
//! page does. It opens from the sign-in sheet, back to which it returns, and from Settings' "Add
//! a device", whose passkey list it reads again once the passkey is added.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use rune::{El, LiveRegion, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Field, Kit, TextInput};

use super::{State, settings};
use crate::client::auth::{self, EnrolFailed};

/// Where the sheet was opened from, and so where it goes back to.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum From {
    #[default]
    SignIn,
    Settings,
}

/// The sheet's state.
#[derive(Default)]
pub(crate) struct Enrol {
    pub(crate) open: bool,
    pub(crate) from: From,
    /// The code as typed. A failure leaves it as it is.
    pub(crate) code: TextEdit,
    /// The device's prompt is up, or `yardd` is asked.
    pub(crate) busy: bool,
    pub(crate) failed: Option<EnrolFailed>,
    /// Counts the sheet's enrolments: Cancel ends the one in flight, and its answer, when it
    /// comes, belongs to a sheet that is gone.
    epoch: u64,
    /// Cleared by Cancel, so the enrolment in flight stops short of spending the code.
    live: Arc<AtomicBool>,
}

const ASK: &str =
    "On the yard host, run yard owner enroll --label <name>, then type the code it prints.";

/// Opens the sheet, empty, over the screen `from` names.
pub(crate) fn open(st: &mut State, from: From) {
    let e = &mut st.enrol;
    e.epoch += 1;
    e.live = Arc::new(AtomicBool::new(true));
    e.open = true;
    e.from = from;
    e.code = TextEdit::default();
    e.busy = false;
    e.failed = None;
}

/// From the sign-in sheet's "Enrol with a code".
pub(crate) fn from_sign_in(st: &mut State) {
    open(st, From::SignIn);
}

fn go(st: &mut State, tx: &mut Tx) {
    let code = st.enrol.code.text.trim().to_owned();
    if st.enrol.busy || code.is_empty() {
        return;
    }
    let Some(origin) = st.kept() else {
        return;
    };
    st.enrol.busy = true;
    let live = Arc::clone(&st.enrol.live);
    let epoch = st.enrol.epoch;
    let passkey = Arc::clone(&st.passkey);
    let work = move |fetch: &dyn crate::client::Fetch| {
        auth::enrol_while(fetch, &*passkey, &origin, &code, &|| {
            live.load(Ordering::SeqCst)
        })
    };
    if !super::run(st, work, move |st, answer, tx| {
        landed(st, epoch, answer, tx)
    }) {
        landed(st, epoch, Err(EnrolFailed::Unreachable), tx);
    }
}

/// An enrolment came back. One whose sheet the owner has since cancelled changes nothing.
fn landed(st: &mut State, epoch: u64, answer: Result<(), EnrolFailed>, tx: &mut Tx) {
    if epoch != st.enrol.epoch {
        return;
    }
    st.enrol.busy = false;
    match answer {
        Ok(()) => {
            st.enrol.failed = None;
            st.enrol.open = false;
            st.enrol.code = TextEdit::default();
            match st.enrol.from {
                // Enrolling does not sign in: the owner signs in with the new passkey.
                From::SignIn => super::signin::added(st),
                From::Settings => settings::load(st),
            }
        }
        Err(failed) => {
            if let Some(line) = failed.line() {
                tx.announce(line, LiveRegion::Assertive);
            }
            // A cancelled prompt leaves the sheet as it was, with no line.
            if failed != EnrolFailed::Cancelled {
                st.enrol.failed = Some(failed);
            }
        }
    }
}

fn cancel(st: &mut State) {
    let e = &mut st.enrol;
    e.epoch += 1;
    e.live.store(false, Ordering::SeqCst);
    e.open = false;
    e.busy = false;
    e.failed = None;
    e.code = TextEdit::default();
}

/// The sheet, over whatever is drawn.
pub(crate) fn sheet(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let e = &st.enrol;
    let field = Field::new()
        .label("Code")
        .control(
            TextInput::new(&e.code)
                .selection_color(crate::ui::theme::selection(k))
                .label("Code")
                .width(None)
                .read_only(e.busy)
                .on_edit(|st: &mut State| &mut st.enrol.code)
                .on_submit(go)
                .build(k)
                .key("enrol-code"),
        )
        .build(k);
    let mut body = col()
        .gap(12.0)
        .px(16.0)
        .pb(16.0)
        .child(
            text(ASK)
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .key("enrol-ask"),
        )
        .child(field);
    if let Some(line) = e.failed.as_ref().and_then(EnrolFailed::line) {
        body = body.child(
            text(line)
                .font(k.ty.ui)
                .color(k.c.text_base)
                .wrap()
                .live_region(LiveRegion::Assertive)
                .key("enrol-line"),
        );
    }
    let buttons = row()
        .gap(8.0)
        .child(
            Button::new("Enrol")
                .variant(ButtonVariant::Contrast)
                .disabled(e.busy || e.code.text.trim().is_empty())
                .on_press(go)
                .build(k)
                .key("enrol-go"),
        )
        .child(
            Button::new("Cancel")
                .on_press(cancel)
                .build(k)
                .key("enrol-cancel"),
        );
    Dialog::new("enrol", "Enrol with a code")
        .open(e.open)
        .width(width.min(400.0) - 32.0)
        .fit()
        .close_button(false)
        .click_outside(false)
        .child(body.child(buttons))
        .on_close(cancel)
        .build(k, layer);
}

#[cfg(test)]
mod tests;
