//! The controls on the cards `yardd` writes to the owner (app.md, How the app draws cards;
//! console-api.md, One rule for every card to the owner), drawn as the page draws them, each with
//! its line on its effect: "Ask <role>" on a card whose text has an `Ask <role>: ` line; a park's
//! "Let it continue" and "Hand to a role", through the ticket sheet's Unpark and Move; and an
//! alert's "Dismiss", last. Needs you's Dismiss on each alert and "Dismiss alerts" in its heading,
//! which asks first (console-api.md, Needs you, Dismiss), are here too: one write takes them all.

use std::sync::Arc;

use rune::{El, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::channel::{self, Place};
use super::thread::{Read, Thread};
use super::ticket_sheet::{self, Which};
use super::{Screen, State, home, settings};
use crate::client::Fetch;
use crate::client::needs_you::{self, Owed};
use crate::client::picture::WriteError;
use crate::client::thread::{Post, Thread as Topic};

const SEND_BACK: &str =
    "It runs again with your ruling, to make the change without editing the workflow.";
const ASK: &str = "Opens the role's page with this card's first line quoted in its box.";
const HAND: &str = "The stop and this thread go to the role you pick, with your reason.";
const CONTINUE: &str = "It runs again from where it stopped, with your note if you give one.";
const DISMISS: &str = "Takes it out of Needs you. Yard still resolves it when its cause ends.";
/// The event the console writes in a thread when the owner dismisses its alert.
const DISMISSED: &str = "You dismissed this alert";

/// A thread's owner-card controls: a Dismiss out, and what the last write came to.
#[derive(Default)]
pub struct Owner {
    pub sending: bool,
    pub line: Option<String>,
}

/// Needs you's Dismiss and Dismiss alerts: the question asked first, a write out, its answer.
#[derive(Default)]
pub struct Dismissing {
    /// "Dismiss alerts" was pressed over these alerts: the question waits for its answer, and
    /// lapses once the alerts Needs you holds are not these.
    pub asking: Option<Vec<u64>>,
    pub sending: bool,
    pub line: Option<String>,
}

/// The role an `Ask <role>: ` line in a card's text names (console-api.md, What you can do).
fn asked(p: &Post) -> Option<&str> {
    if p.sender != "yardd" {
        return None;
    }
    p.text.lines().find_map(|l| {
        let rest = l.strip_prefix("Ask ")?;
        let end = rest.find(|c: char| {
            !(c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
        })?;
        (end > 0 && rest[end..].starts_with(": ")).then(|| &rest[..end])
    })
}

/// The card's first line: its headline, else the text's first line.
fn headline(p: &Post) -> String {
    p.headline
        .clone()
        .filter(|h| !h.trim().is_empty())
        .unwrap_or_else(|| p.text.lines().next().unwrap_or_default().to_owned())
}

fn owed(th: &Topic) -> bool {
    th.state == "open" && th.owes.iter().any(|o| o == "owner")
}

/// A park the owner takes: its root carries "Let it continue" and "Hand to a role".
fn park(th: &Topic) -> Option<&str> {
    (th.kind == "park" && owed(th)).then_some(())?;
    th.ticket.as_deref()
}

/// An alert to the owner, open and not dismissed: its root carries Dismiss. A park cannot be
/// dismissed.
fn alert(th: &Topic) -> bool {
    let root = th.posts.first();
    root.is_some_and(|r| r.kind == "alert")
        && th.to.as_deref() == Some("owner")
        && th.kind != "park"
        && owed(th)
        && !th
            .posts
            .iter()
            .any(|p| p.kind == "event" && p.sender == "owner" && p.text == DISMISSED)
}

fn effect(words: String, k: &Kit) -> El {
    text(words)
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
        .w_full()
}

fn control(
    label: String,
    key: String,
    busy: bool,
    press: impl Fn(&mut State, &mut Tx) + 'static,
    k: &Kit,
) -> El {
    row().child(
        Button::new(label)
            .variant(ButtonVariant::Outline)
            .disabled(busy)
            .on_press(press)
            .build(k)
            .key(key),
    )
}

/// The controls under post `p` of thread `t`, when it is a card `yardd` wrote to the owner.
pub(super) fn controls(t: &Thread, p: &Post, k: &Kit) -> Option<El> {
    let Read::Ready(th) = &t.read else {
        return None;
    };
    let root = th.posts.first().is_some_and(|r| r.id == p.id);
    let ask = asked(p);
    let park = park(th).filter(|_| root);
    let dismiss = root && alert(th);
    if ask.is_none() && park.is_none() && !dismiss {
        return None;
    }
    let mut out = col()
        .key(format!("owner-card-{}", p.id))
        .w_full()
        .gap(6.0)
        .pt(4.0);
    if let Some(role) = ask {
        let label = format!("Ask {}", home::name(role));
        let (role, quote) = (role.to_owned(), format!("> {}\n\n", headline(p)));
        let press = move |st: &mut State, tx: &mut Tx| ask_role(st, &role, &quote, tx);
        out = out
            .child(control(label, format!("ask-{}", p.id), false, press, k))
            .child(effect(ASK.into(), k));
    }
    if let Some(ticket) = park {
        let id = th.id;
        let plain = matches!(th.park_offer.as_deref(), None | Some("plain"));
        if plain {
            let ticket = ticket.to_owned();
            let press =
                move |st: &mut State, tx: &mut Tx| sheet(st, id, &ticket, Which::Unpark, tx);
            out = out
                .child(control(
                    "Let it continue".into(),
                    format!("continue-{}", p.id),
                    false,
                    press,
                    k,
                ))
                .child(effect(CONTINUE.into(), k));
        } else {
            out = out.child(effect(cannot(ticket, th.park_offer.as_deref()), k));
            if th.park_offer.as_deref() == Some("push") {
                let ticket = ticket.to_owned();
                let press =
                    move |st: &mut State, tx: &mut Tx| sheet(st, id, &ticket, Which::Ruling, tx);
                out = out
                    .child(control(
                        "Send back without the workflow change".into(),
                        format!("send-back-{}", p.id),
                        false,
                        press,
                        k,
                    ))
                    .child(effect(SEND_BACK.into(), k));
            }
        }
        let ticket = ticket.to_owned();
        let press = move |st: &mut State, tx: &mut Tx| sheet(st, id, &ticket, Which::Move, tx);
        out = out
            .child(control(
                "Hand to a role".into(),
                format!("hand-{}", p.id),
                false,
                press,
                k,
            ))
            .child(effect(HAND.into(), k));
    }
    if dismiss {
        let id = th.id;
        out = out
            .child(control(
                "Dismiss".into(),
                format!("dismiss-{}", p.id),
                t.owner.sending,
                move |st: &mut State, _: &mut Tx| dismiss_thread(st, id),
                k,
            ))
            .child(effect(DISMISS.into(), k));
    }
    if let Some(l) = &t.owner.line {
        out = out.child(effect(l.clone(), k).key(format!("owner-line-{}", p.id)));
    }
    Some(out)
}

/// Why a park cannot simply continue, by its `park_offer` (the page's park bar).
fn cannot(ticket: &str, offer: Option<&str>) -> String {
    match offer {
        Some("close") => format!(
            "{ticket} cannot simply continue: the close's save changes a workflow, which needs the \
             workflows permission. A holder of it pushes the commit to refs/yard/closed/{ticket} \
             and then unparks."
        ),
        Some("unknown") => format!(
            "{ticket} cannot simply continue: the push changes a workflow, which needs the \
             workflows permission. The park was recorded before yardd kept the remote branch's \
             head: a holder of the permission pushes the held head and then unparks."
        ),
        _ => format!(
            "{ticket} cannot simply continue: the push changes a workflow, which needs the \
             workflows permission, and no push of it is recorded yet."
        ),
    }
}

/// "Ask <role>": the role's page, its box quoting the card's first line.
fn ask_role(st: &mut State, role: &str, quote: &str, tx: &mut Tx) {
    // A thread drawn over the main column would hide the role's page and its box.
    if super::rail_covers(st) {
        super::back(st, tx);
    }
    channel::open(st, Place::Role(role.to_owned()), tx);
    if let Some((_, Screen::Channel(c))) = st.screens.last_mut() {
        c.draft.quote(quote);
    }
}

/// The ticket sheet over the thread, which it reads again once its write is taken.
fn sheet(st: &mut State, thread: u64, ticket: &str, which: Which, tx: &mut Tx) {
    let open = st.nav.entries().to_vec();
    let page = st.screens.iter().find_map(|(i, s)| match s {
        Screen::Thread(t) if t.id == thread && open.contains(i) => Some(*i),
        _ => None,
    });
    if let Some(page) = page {
        ticket_sheet::open(st, page, ticket.to_owned(), which, tx);
    }
}

/// The ticket sheet's write over thread screen `page` was taken: the card says so, and the
/// thread reads again.
pub(super) fn sheet_landed(st: &mut State, page: u64, said: &str) {
    let id = match st.screens.iter_mut().find(|(i, _)| *i == page) {
        Some((_, Screen::Thread(t))) => {
            t.owner.line = Some(said.to_owned());
            t.id
        }
        _ => return,
    };
    super::thread::refresh(st, id);
}

type Land = Arc<dyn Fn(&mut State, Result<String, WriteError>) + Send + Sync>;

/// Sends the dismiss of `topics`, and once more after a sign-in when the console asks for one.
fn send(st: &mut State, topics: Vec<u64>, land: Land, again: bool) {
    let Some(origin) = st.kept() else {
        return land(st, Err(WriteError::NoAnswer));
    };
    let (ids, held) = (topics.clone(), Arc::clone(&land));
    let started = super::run(
        st,
        move |f: &dyn Fetch| needs_you::dismiss(f, &origin, &ids),
        move |st, answer, _| match answer {
            Err(WriteError::SignIn) if !again => {
                let then: super::signin::Again = Box::new(move |st, signed| match signed {
                    true => send(st, topics, held, true),
                    false => held(st, Err(WriteError::SignIn)),
                });
                super::signin::refused(st, then);
            }
            answer => held(st, answer),
        },
    );
    if !started {
        land(st, Err(WriteError::NoAnswer));
    }
}

fn dismiss_thread(st: &mut State, id: u64) {
    let Some(t) = super::thread::find(st, id).filter(|t| !t.owner.sending) else {
        return;
    };
    t.owner.sending = true;
    t.owner.line = Some("Sending".into());
    let land: Land = Arc::new(move |st, answer| {
        if let Some(t) = super::thread::find(st, id) {
            t.owner.sending = false;
            t.owner.line = Some(settings::said(answer, "Dismissed"));
        }
        super::thread::refresh(st, id);
        home::refresh(st);
    });
    send(st, vec![id], land, false);
}

/// The id of Needs you's screen: the open Needs you screen, else Home, whose read the Mac's main
/// column draws it from.
fn dismissing_id(st: &State) -> Option<u64> {
    let open = st.nav.entries().to_vec();
    let needs = st
        .screens
        .iter()
        .any(|(i, s)| open.contains(i) && matches!(s, Screen::Needs(_)));
    st.screens.iter().find_map(|(i, s)| match s {
        Screen::Needs(_) if open.contains(i) => Some(*i),
        Screen::Home(_) if !needs => Some(*i),
        _ => None,
    })
}

/// Needs you's state on screen `id`.
fn dismissing_at(st: &mut State, id: u64) -> Option<&mut Dismissing> {
    st.screens.iter_mut().find_map(|(i, s)| match s {
        Screen::Needs(n) if *i == id => Some(&mut n.dismiss),
        Screen::Home(h) if *i == id => Some(&mut h.dismiss),
        _ => None,
    })
}

/// Dismisses `topics` from Needs you, then reads Home (and so Needs you) again. The answer lands
/// on the screen that sent it and on any Needs you opened since, or on the next one opened when
/// none is open by then.
fn dismiss_needs(st: &mut State, topics: Vec<u64>) {
    let Some(screen) = dismissing_id(st) else {
        return;
    };
    let Some(d) = dismissing_at(st, screen).filter(|d| !d.sending) else {
        return;
    };
    d.asking = None;
    d.sending = true;
    d.line = Some("Sending".into());
    st.needs_out = true;
    let land: Land = Arc::new(move |st, answer| {
        let said = settings::said(answer, "Dismissed");
        st.needs_out = false;
        let open = st.nav.entries().to_vec();
        let needs = st.screens.iter().find_map(|(i, s)| match s {
            Screen::Needs(_) if open.contains(i) => Some(*i),
            _ => None,
        });
        // The owner left Needs you and none is open: the next one opened shows the answer.
        if needs.is_none() && !open.contains(&screen) {
            st.needs_said = Some(said.clone());
        }
        // The screen that sent it, and a Needs you opened since, which began as sending.
        for id in std::iter::once(screen).chain(needs.filter(|n| *n != screen)) {
            if let Some(d) = dismissing_at(st, id) {
                d.sending = false;
                d.line = Some(said.clone());
            }
        }
        home::refresh(st);
    });
    send(st, topics, land, false);
}

fn ask(on: Option<Vec<u64>>) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(d) = dismissing_id(st).and_then(|id| dismissing_at(st, id)) {
            d.asking = on.clone();
        }
    }
}

fn alert_ids(owed: &[Owed]) -> Vec<u64> {
    owed.iter().filter(|t| t.alert()).map(|t| t.id).collect()
}

/// Whether the question is still about the alerts Needs you holds.
fn asking(owed: &[Owed], d: &Dismissing) -> bool {
    d.asking.as_ref().is_some_and(|a| *a == alert_ids(owed))
}

/// "Dismiss alerts" for Needs you's heading, while it holds an alert.
pub(super) fn dismiss_alerts(owed: &[Owed], d: &Dismissing, k: &Kit) -> Option<El> {
    owed.iter().any(Owed::alert).then(|| {
        Button::new("Dismiss alerts")
            .variant(ButtonVariant::Ghost)
            .disabled(d.sending || asking(owed, d))
            .on_press(ask(Some(alert_ids(owed))))
            .build(k)
            .key("dismiss-alerts")
    })
}

/// Under Needs you's heading: the question "Dismiss alerts" asks first, and the last answer.
pub(super) fn needs_lines(owed: &[Owed], d: &Dismissing, k: &Kit) -> Option<El> {
    let alerts = alert_ids(owed);
    let mut out = col().w_full().px(16.0).pb(8.0).gap(6.0);
    if asking(owed, d) && !alerts.is_empty() {
        let n = alerts.len();
        let what = if n == 1 {
            "1 alert".to_owned()
        } else {
            format!("{n} alerts")
        };
        out = out.key("dismiss-alerts-ask").child(
            text(format!(
                "Take {what} out of Needs you? Questions and stops stay."
            ))
            .font(k.ty.ui)
            .color(k.c.text_base)
            .wrap()
            .w_full(),
        );
        out = out.child(
            row()
                .w_full()
                .flex_wrap()
                .gap(8.0)
                .child(
                    Button::new("Dismiss alerts")
                        .variant(ButtonVariant::Contrast)
                        .on_press(move |st: &mut State| dismiss_needs(st, alerts.clone()))
                        .build(k)
                        .key("dismiss-alerts-confirm"),
                )
                .child(
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(ask(None))
                        .build(k)
                        .key("dismiss-alerts-cancel"),
                ),
        );
    } else if let Some(l) = &d.line {
        out = out.child(effect(l.clone(), k).key("dismiss-line"));
    } else {
        return None;
    }
    Some(out)
}

/// Dismiss beside an alert's row in Needs you.
pub(super) fn dismiss_row(t: &Owed, d: &Dismissing, k: &Kit) -> Option<El> {
    let id = t.id;
    t.alert().then(|| {
        el_pad(
            Button::new("Dismiss")
                .variant(ButtonVariant::Ghost)
                .disabled(d.sending)
                .on_press(move |st: &mut State| dismiss_needs(st, vec![id]))
                .build(k)
                .key(format!("dismiss-{id}")),
        )
    })
}

fn el_pad(button: El) -> El {
    row().pr(16.0).center_y().child(button)
}

#[cfg(test)]
#[path = "owner_cards_tests.rs"]
mod tests;
