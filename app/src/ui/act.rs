//! The stopping controls (console-api.md Amendment (13)): Restart a role, Stop a lane and Restart
//! the workers. Each row of Settings opens this sheet, which says what the control does and
//! asks for what it acts on; nothing is sent until Confirm is pressed.

use std::sync::Arc;

use rune::{El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::settings::{self, choice, note};
use super::{Device, Screen, State, home, signin};
use crate::client::Fetch;
use crate::client::picture::WriteError;
use crate::client::settings::{self as client, Stop};
use crate::client::tickets::{self, Ticket};

/// What a Stop request sends: `client::stop` with the passkey and the Stop, held for a retry.
type Job = Arc<dyn Fn(&dyn Fetch, &str) -> Result<String, WriteError> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopping {
    Role,
    Lane,
    Workers,
}

impl Stopping {
    fn title(self) -> &'static str {
        match self {
            Stopping::Role => "Restart a role",
            Stopping::Lane => "Stop a lane",
            Stopping::Workers => "Restart yardd's workers",
        }
    }

    /// The page's own words for the sheet.
    fn about(self) -> &'static str {
        match self {
            Stopping::Role => {
                "Stops the role's running sessions and starts their unfinished work again. Nothing on the board is lost. Lanes keep running."
            }
            Stopping::Lane => {
                "The lane's current job is cancelled and the ticket is parked with the reason \"stopped by you\". Its worktree and PR stay."
            }
            Stopping::Workers => {
                "The worker process on each connected lane host restarts itself. Running jobs keep running: they outlive the worker, which picks them up again when it reconnects. A host that is not connected is named in the answer. The store is not touched."
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Line {
    PickFirst,
    Other(String),
}

pub(crate) struct Act {
    pub(crate) which: Stopping,
    /// What it can act on, as `(id, label)`: the roles, or the tickets in flight.
    pub(crate) choices: Vec<(String, String)>,
    pub(crate) pick: Option<String>,
    pub(crate) why: TextEdit,
    /// The tickets are being read.
    pub(crate) reading: bool,
    pub(crate) busy: bool,
    pub(crate) line: Option<Line>,
    /// The ticket page this form opened from, at its stack id (D-1518-1): an accepted Stop closes
    /// the form and reads that page again, with the console's warning on it.
    pub(crate) page: Option<u64>,
    /// A Stop the console refused: the page reads again when the form closes.
    pub(crate) reread: bool,
}

pub(crate) fn open(st: &mut State, which: Stopping) {
    let choices = match which {
        Stopping::Role => home::role_names(st)
            .into_iter()
            .map(|r| {
                let name = home::name(&r);
                (r, name)
            })
            .collect(),
        Stopping::Lane | Stopping::Workers => Vec::new(),
    };
    let reading = which == Stopping::Lane;
    let act = Act {
        which,
        choices,
        pick: None,
        why: TextEdit::default(),
        reading,
        busy: false,
        line: None,
        page: None,
        reread: false,
    };
    super::push(st, Screen::Act(act));
    if reading {
        read_tickets(st);
    }
}

/// Stop from a running ticket's page (D-1518-1): the form with that ticket already picked, over
/// the page at stack id `page`.
pub(crate) fn open_for_ticket(st: &mut State, page: u64, id: String, label: String) {
    let act = Act {
        which: Stopping::Lane,
        choices: vec![(id.clone(), label)],
        pick: Some(id),
        why: TextEdit::default(),
        reading: false,
        busy: false,
        line: None,
        page: Some(page),
        reread: false,
    };
    super::push(st, Screen::Act(act));
}

/// Stop a lane takes any ticket with a live claim that is not parked, a job running or not, so
/// it offers the tickets in flight and not only those with a job running.
fn read_tickets(st: &mut State) {
    let id = *st.nav.top();
    let Some(origin) = st.kept() else {
        return listed(st, id, None);
    };
    let started = super::run(
        st,
        move |f| tickets::get(f, &origin).ok(),
        move |st, found, _| listed(st, id, found),
    );
    if !started {
        listed(st, id, None);
    }
}

fn listed(st: &mut State, id: u64, found: Option<Vec<Ticket>>) {
    let Some((_, Screen::Act(a))) = st.screens.iter_mut().find(|(i, _)| *i == id) else {
        return;
    };
    a.reading = false;
    match found {
        Some(found) => {
            a.choices = found
                .into_iter()
                .filter(Ticket::in_flight)
                .map(|t| (t.id.clone(), format!("{} {}", t.id, t.title)))
                .collect();
        }
        None => a.line = Some(Line::Other("Could not read the tickets".into())),
    }
}

fn find(st: &mut State) -> Option<&mut Act> {
    match st.top_mut() {
        Screen::Act(a) => Some(a),
        _ => None,
    }
}

/// What Confirm would send, once everything it needs is given.
fn ready(a: &Act) -> Option<Stop> {
    match a.which {
        Stopping::Role => a.pick.clone().map(Stop::RestartRole),
        Stopping::Lane => {
            let why = a.why.text.trim();
            (!why.is_empty()).then_some(())?;
            Some(Stop::Lane {
                ticket: a.pick.clone()?,
                why: why.to_owned(),
            })
        }
        Stopping::Workers => Some(Stop::RestartWorkers),
    }
}

fn confirm(st: &mut State) {
    let Some(a) = find(st).filter(|a| !a.busy) else {
        return;
    };
    let Some(stop) = ready(a) else {
        a.line = Some(match a.which {
            Stopping::Lane if a.pick.is_some() => Line::Other("Say why you are stopping it".into()),
            _ => Line::PickFirst,
        });
        return;
    };
    let page = a.page;
    a.busy = true;
    a.line = Some(Line::Other("Sending".into()));
    let passkey = st.passkey.clone();
    let job = move |f: &dyn Fetch, o: &str| client::stop(f, &*passkey, o, &stop);
    match page {
        Some(page) => {
            let form = *st.nav.top();
            send_from_page(st, form, page, Arc::new(job), false);
        }
        None => settings::send(st, job, landed),
    }
}

/// Sends a Stop from a ticket's page: [`settings::send`]'s send, with its sign-in retry, landing
/// in [`landed_from_page`] instead of the form's own line. `form` is the Act that asked; `page` is
/// the ticket page under it. Both are named here, not read back from the form, because the owner
/// may press Back while the write is out and take the form off the stack.
fn send_from_page(st: &mut State, form: u64, page: u64, job: Job, again: bool) {
    let Some(origin) = st.kept() else {
        return landed_from_page(st, form, page, Err(WriteError::NoAnswer));
    };
    let held = Arc::clone(&job);
    let started = super::run(
        st,
        move |f| held(f, &origin),
        move |st, answer, _| match answer {
            Err(WriteError::SignIn) if !again => {
                let then: signin::Again = Box::new(move |st, signed| {
                    if signed {
                        send_from_page(st, form, page, job, true);
                    } else {
                        landed_from_page(st, form, page, Err(WriteError::SignIn));
                    }
                });
                signin::refused(st, then);
            }
            answer => landed_from_page(st, form, page, answer),
        },
    );
    if !started {
        landed_from_page(st, form, page, Err(WriteError::NoAnswer));
    }
}

/// An accepted Stop closes the form and the page reads again (D-1518-1); its warning, the answer's
/// second line, is the page's. A refused Stop keeps the form and its reason, and the page reads
/// again when the form closes, or now if the owner has already left the form.
fn landed_from_page(st: &mut State, form: u64, page: u64, answer: Result<String, WriteError>) {
    let open = st
        .screens
        .iter_mut()
        .find(|(i, _)| *i == form)
        .and_then(|(_, s)| match s {
            Screen::Act(a) => Some(a),
            _ => None,
        });
    let text = match answer {
        Ok(text) => {
            if let Some(a) = open {
                a.busy = false;
            }
            text
        }
        Err(e) => {
            let refused = matches!(e, WriteError::Refused(_));
            match open {
                Some(a) => {
                    a.busy = false;
                    a.reread = refused;
                    a.line = Some(Line::Other(e.line()));
                }
                None if refused => super::ticket::refresh(st, page),
                None => {}
            }
            return;
        }
    };
    let warning = text
        .split_once('\n')
        .map(|(_, w)| w.trim().to_owned())
        .filter(|w| !w.is_empty());
    if *st.nav.top() == form {
        super::back(st);
    }
    super::ticket::stopped(st, page, warning);
}

fn landed(screen: &mut Screen, answer: Result<String, WriteError>) {
    if let Screen::Act(a) = screen {
        a.busy = false;
        a.line = Some(Line::Other(settings::said(answer, "Done")));
    }
}

pub(crate) fn view(a: &Act, k: &Kit, back: bool, device: &Device) -> El {
    let mut body = col()
        .w_full()
        .pt(8.0)
        .pb(16.0)
        .child(note(a.which.about(), k));
    if a.which != Stopping::Workers {
        if a.reading {
            body = body.child(note("Reading", k));
        } else if a.choices.is_empty() {
            body = body.child(note("Nothing to pick", k));
        }
        for (id, label) in &a.choices {
            let picked = a.pick.as_deref() == Some(id.as_str());
            let held = id.clone();
            body = body.child(choice(format!("pick-{id}"), label, picked, k).on_press(
                move |st: &mut State| {
                    if let Some(a) = find(st) {
                        a.pick = Some(held.clone());
                        if matches!(a.line, Some(Line::PickFirst)) {
                            a.line = None;
                        }
                    }
                },
            ));
        }
    }
    if a.which == Stopping::Lane {
        body = body.child(
            col()
                .w_full()
                .px(16.0)
                .gap(4.0)
                .child(
                    text("Why are you stopping it?")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap(),
                )
                .child(
                    TextInput::new(&a.why)
                        .selection_color(crate::ui::theme::selection(k))
                        .label("Why are you stopping it?")
                        .width(None)
                        .read_only(a.busy)
                        .on_edit_opt(|st: &mut State| match st.top_mut() {
                            Screen::Act(a) => Some(&mut a.why),
                            // Rune may ask after the screen has gone (t-1177): the event is dropped.
                            _ => None,
                        })
                        .build(k)
                        .key("act-why"),
                )
                .child(
                    text("Flywheel is told, and the ticket's record keeps it.")
                        .font(k.ty.small)
                        .color(k.c.text_muted)
                        .wrap(),
                ),
        );
    }
    let variant = match a.which {
        Stopping::Role => ButtonVariant::Contrast,
        _ => ButtonVariant::Danger,
    };
    body = body.child(
        row().px(16.0).pt(12.0).child(
            Button::new("Confirm")
                .variant(variant)
                .disabled(a.busy)
                .on_press(confirm)
                .build(k)
                .key("act-confirm"),
        ),
    );
    if let Some(l) = &a.line {
        let message = match l {
            Line::PickFirst => "Pick one first",
            Line::Other(message) => message,
        };
        body = body.child(note(message.to_owned(), k).key("act-line"));
    }
    col()
        .key("act")
        .w_full()
        .h_full()
        .child(settings::head(a.which.title(), back, k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(match a.page {
                    Some(_) => body,
                    None => super::settings::column(body, k, device),
                }),
        )
}
