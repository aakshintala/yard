//! The ticket page's two writes (D-327-1 (2)), each a sheet sent through the app's signed-write
//! path: Unpark, with an optional note and, when the console answers that blockers are still
//! open, a confirm step listing them; and Move to a role, a role picker and a required why.
//! Nothing is sent until Confirm. A write taken closes the sheet and the page reads again.

use std::sync::Arc;

use rune::{El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::settings::{self, choice, note};
use super::{Device, Screen, State, home};
use crate::client::Fetch;
use crate::client::picture::WriteError;
use crate::client::ticket::{self as client, Unparked};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Which {
    Unpark,
    /// Unpark with a required ruling: a park whose push changes a workflow, sent back to make
    /// the change without editing the workflow.
    Ruling,
    Move,
}

pub(crate) struct TicketSheet {
    pub(crate) which: Which,
    /// The ticket page's id on the stack, read again once a write is taken.
    page: u64,
    pub(crate) ticket: String,
    /// The note for Unpark, or the why for Move.
    pub(crate) words: TextEdit,
    /// The roles Move offers, as `(role, name)`.
    roles: Vec<(String, String)>,
    pub(crate) pick: Option<String>,
    /// The blockers the console said are still open: Confirm then sends past them.
    pub(crate) blockers: Option<Vec<String>>,
    pub(crate) busy: bool,
    pub(crate) line: Option<String>,
}

pub(crate) fn open(st: &mut State, page: u64, ticket: String, which: Which) {
    let roles = match which {
        Which::Move => home::role_names(st)
            .into_iter()
            .map(|r| {
                let name = home::name(&r);
                (r, name)
            })
            .collect(),
        Which::Unpark | Which::Ruling => Vec::new(),
    };
    let sheet = TicketSheet {
        which,
        page,
        ticket,
        words: TextEdit::default(),
        roles,
        pick: None,
        blockers: None,
        busy: false,
        line: None,
    };
    super::push(st, Screen::TicketSheet(sheet));
}

fn find(st: &mut State, id: u64) -> Option<&mut TicketSheet> {
    match st.screens.iter_mut().find(|(i, _)| *i == id) {
        Some((_, Screen::TicketSheet(s))) => Some(s),
        _ => None,
    }
}

/// The sheet's field, or `None` once its screen has gone: Rune may ask for the field after the
/// move has landed and the sheet closed (t-1177), and that input is dropped.
pub(super) fn words(st: &mut State) -> Option<&mut TextEdit> {
    match st.top_mut() {
        Screen::TicketSheet(s) => Some(&mut s.words),
        _ => None,
    }
}

/// What a write came back with: Unpark's answer, or Move's words.
enum Sent {
    Unpark(Unparked),
    Move(String),
}

type Job = Arc<dyn Fn(&dyn Fetch, &str) -> Result<Sent, WriteError> + Send + Sync>;

fn confirm(st: &mut State) {
    let id = *st.nav.top();
    let passkey = st.passkey.clone();
    let Some(s) = find(st, id).filter(|s| !s.busy) else {
        return;
    };
    let ticket = s.ticket.clone();
    let words = s.words.text.trim().to_owned();
    let job: Job = match s.which {
        Which::Unpark | Which::Ruling => {
            if s.which == Which::Ruling && words.is_empty() {
                s.line = Some("Give the ruling first".into());
                return;
            }
            let past = s.blockers.is_some();
            Arc::new(move |f, o| {
                client::unpark(f, &*passkey, o, &ticket, &words, past).map(Sent::Unpark)
            })
        }
        Which::Move => {
            let Some(to) = s.pick.clone() else {
                s.line = Some("Pick a role first".into());
                return;
            };
            if words.is_empty() {
                s.line = Some("Say why you are moving it".into());
                return;
            }
            Arc::new(move |f, o| {
                client::park_move(f, &*passkey, o, &ticket, &to, &words).map(Sent::Move)
            })
        }
    };
    s.busy = true;
    s.line = Some("Sending".into());
    dispatch(st, id, job, false);
}

/// Sends `job`, and once more after a sign-in when the console asks for one.
fn dispatch(st: &mut State, id: u64, job: Job, again: bool) {
    let Some(origin) = st.kept() else {
        return landed(st, id, Err(WriteError::NoAnswer));
    };
    let held = Arc::clone(&job);
    let started = super::run(
        st,
        move |f| held(f, &origin),
        move |st, answer, _| match answer {
            Err(WriteError::SignIn) if !again => {
                let then: super::signin::Again = Box::new(move |st, signed| {
                    if signed {
                        dispatch(st, id, job, true);
                    } else {
                        landed(st, id, Err(WriteError::SignIn));
                    }
                });
                super::signin::refused(st, then);
            }
            answer => landed(st, id, answer),
        },
    );
    if !started {
        landed(st, id, Err(WriteError::NoAnswer));
    }
}

fn landed(st: &mut State, id: u64, answer: Result<Sent, WriteError>) {
    let Some(s) = find(st, id) else { return };
    s.busy = false;
    let said = match answer {
        Ok(Sent::Unpark(Unparked::Confirm(blockers))) => {
            s.blockers = Some(blockers);
            s.line = None;
            return;
        }
        Ok(Sent::Unpark(Unparked::Done(words))) => settings::said(Ok(words), "Unparked"),
        Ok(Sent::Move(words)) => settings::said(Ok(words), "Moved"),
        Err(e) => {
            s.line = Some(e.line());
            return;
        }
    };
    let page = s.page;
    if *st.nav.top() == id {
        super::back(st);
    }
    // The sheet opened from a park card in a thread says so there.
    super::owner_cards::sheet_landed(st, page, &said);
    if let Some((_, Screen::Ticket(t))) = st.screens.iter_mut().find(|(i, _)| *i == page) {
        t.line = Some(said);
    }
    super::ticket::refresh(st, page);
}

pub(crate) fn view(s: &TicketSheet, k: &Kit, back: bool, _device: &Device) -> El {
    let (title, about) = match s.which {
        Which::Unpark => (
            format!("Unpark {}", s.ticket),
            "The ticket goes back to the ready list and runs again from where it stopped.",
        ),
        Which::Ruling => (
            format!("Send back {}", s.ticket),
            "It runs again with your ruling, to make the change without editing the workflow.",
        ),
        Which::Move => (
            format!("Move {} to a role", s.ticket),
            "The park is handed to the role you pick, which is told why.",
        ),
    };
    let mut body = col().w_full().pt(8.0).pb(16.0).child(note(about, k));
    for (role, name) in &s.roles {
        let picked = s.pick.as_deref() == Some(role.as_str());
        let held = role.clone();
        body = body.child(choice(format!("pick-{role}"), name, picked, k).on_press(
            move |st: &mut State| {
                if let Screen::TicketSheet(s) = st.top_mut() {
                    s.pick = Some(held.clone());
                }
            },
        ));
    }
    let label = match s.which {
        Which::Unpark => "A note for the ticket (optional)",
        Which::Ruling => "Your ruling",
        Which::Move => "Why are you moving it?",
    };
    body = body.child(
        col().w_full().px(16.0).pt(8.0).child(
            TextInput::new(&s.words)
                .selection_color(crate::ui::theme::selection(k))
                .label(label)
                .width(None)
                .read_only(s.busy)
                .on_edit_opt(words)
                .build(k)
                .key("ticket-sheet-words"),
        ),
    );
    let mut press = "Confirm";
    if let Some(blockers) = &s.blockers {
        press = "Unpark anyway";
        let mut list = col()
            .key("ticket-sheet-blockers")
            .w_full()
            .px(16.0)
            .pt(12.0)
            .gap(4.0)
            .child(
                text("These blockers are still open:")
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base),
            );
        for b in blockers {
            list = list.child(super::icons::bulleted(
                text(b.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .wrap()
                    .grow(1.0)
                    .min_w(0.0),
                k.ty.ui,
                k.c.text_base,
            ));
        }
        body = body.child(list);
    }
    body = body.child(
        row().px(16.0).pt(12.0).child(
            Button::new(press)
                .variant(ButtonVariant::Contrast)
                .disabled(s.busy)
                .on_press(confirm)
                .build(k)
                .key("ticket-sheet-confirm"),
        ),
    );
    if let Some(l) = &s.line {
        body = body.child(note(l.clone(), k).key("ticket-sheet-line"));
    }
    col()
        .key("ticket-sheet")
        .w_full()
        .h_full()
        .child(settings::head(&title, back, k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body),
        )
}
