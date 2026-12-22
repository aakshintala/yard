//! The stopping controls (console-api.md Amendment (13)): Restart a role, Stop a lane and Restart
//! the workers. Each row of Settings opens this sheet, which says what the control does and
//! asks for what it acts on; nothing is sent until Confirm is pressed.

use rune::{El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::settings::{self, line, note};
use super::{Device, Screen, State, home};
use crate::client::picture::WriteError;
use crate::client::settings::{self as client, Stop};
use crate::client::tickets::{self, Ticket};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopping {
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
            Stopping::Role => "Stops the role's current session. It starts again the next time something is addressed to it. Nothing on the board is lost. Lanes keep running.",
            Stopping::Lane => "The lane's current job is cancelled and the ticket is parked with the reason \"stopped by you\". Its worktree and PR stay.",
            Stopping::Workers => "The worker process on each connected lane host restarts itself. Running jobs keep running: they outlive the worker, which picks them up again when it reconnects. A host that is not connected is named in the answer. The store is not touched.",
        }
    }
}

pub struct Act {
    pub which: Stopping,
    /// What it can act on, as `(id, label)`: the roles, or the tickets in flight.
    pub choices: Vec<(String, String)>,
    pub pick: Option<String>,
    pub why: TextEdit,
    /// The tickets are being read.
    pub reading: bool,
    pub busy: bool,
    pub line: Option<String>,
}

pub fn open(st: &mut State, which: Stopping) {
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
    let act = Act { which, choices, pick: None, why: TextEdit::default(), reading, busy: false, line: None };
    super::push(st, Screen::Act(act));
    if reading {
        read_tickets(st);
    }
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
        None => a.line = Some("Could not read the tickets".into()),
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
            Some(Stop::StopLane { ticket: a.pick.clone()?, why: why.to_owned() })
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
            Stopping::Lane if a.pick.is_some() => "Say why you are stopping it".into(),
            _ => "Pick one first".into(),
        });
        return;
    };
    a.busy = true;
    a.line = Some("Sending".into());
    let passkey = st.passkey.clone();
    settings::send(st, move |f, o| client::stop(f, &*passkey, o, &stop), landed);
}

fn landed(screen: &mut Screen, answer: Result<String, WriteError>) {
    if let Screen::Act(a) = screen {
        a.busy = false;
        a.line = Some(settings::said(answer, "Done"));
    }
}

pub fn view(a: &Act, k: &Kit, back: bool, _device: &Device) -> El {
    let mut body = col().w_full().pt(8.0).pb(16.0).child(note(a.which.about(), k));
    if a.which != Stopping::Workers {
        if a.reading {
            body = body.child(note("Reading", k));
        } else if a.choices.is_empty() {
            body = body.child(note("Nothing to pick", k));
        }
        for (id, label) in &a.choices {
            let picked = a.pick.as_deref() == Some(id.as_str());
            let held = id.clone();
            let shown = if picked { format!("✓ {label}") } else { label.clone() };
            body = body.child(line(format!("pick-{id}"), &shown, None, false, k).on_press(
                move |st: &mut State| {
                    if let Some(a) = find(st) {
                        a.pick = Some(held.clone());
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
                    TextInput::new(&a.why).selection_color(crate::ui::theme::selection(k))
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
        body = body.child(note(l.clone(), k).key("act-line"));
    }
    col()
        .key("act")
        .w_full()
        .h_full()
        .child(settings::head(a.which.title(), back, k))
        .child(col().w_full().grow(1.0).min_h(0.0).scroll(ScrollSpec::default()).child(body))
}
