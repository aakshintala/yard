//! The controls on the cards `yardd` writes to the owner (app.md, How the app draws cards;
//! console-api.md, One rule for every card to the owner), drawn as the page draws them, each with
//! its line on its effect: "Ask <role>" on a card whose text has an `Ask <role>: ` line, and a
//! park's "Let it continue" and "Hand to a role", through the ticket sheet's Unpark and Move. An
//! alert's Dismiss is text at the right of its header, with no line (D-843-1 (3)); the write it
//! sends is the one Needs you's swipe and Select send too (`needs.rs`).

use std::sync::Arc;

use rune::{El, col, row, text};
use rune_kit::{ButtonVariant, Kit};

use super::channel::{self, Place};
use super::thread::{Read, Thread};
use super::ticket_sheet::{self, Which};
use super::{Screen, State, home};
use crate::client::Fetch;
use crate::client::needs_you;
use crate::client::picture::WriteError;
use crate::client::thread::{Post, Thread as Topic};

const SEND_BACK: &str =
    "It runs again with your ruling, to make the change without editing the workflow.";
const ASK: &str = "Opens the role's page with this card's first line quoted in its box.";
const HAND: &str = "The stop and this thread go to the role you pick, with your reason.";
const CONTINUE: &str = "It runs again from where it stopped, with your note if you give one.";
/// The event the console writes in a thread when the owner dismisses its alert.
const DISMISSED: &str = "You dismissed this alert";

/// A thread's owner-card controls: what the last write came to, and its header's Dismiss.
#[derive(Default)]
pub(crate) struct Owner {
    pub(crate) line: Option<String>,
    pub(crate) dismiss: Header,
}

/// What an alert's Dismiss in its header reads (D-843-1 (3)).
#[derive(Default, Clone, PartialEq, Debug)]
pub(crate) enum Header {
    /// "Dismiss".
    #[default]
    Ready,
    /// "Dismissing…": the write is out, and a tap does nothing.
    Sending,
    /// "Dismissed": yardd took it.
    Done,
    /// "Not sent: <reason>", until the next tap, which reads "Dismiss" again.
    Failed(String),
}

/// The role an `Ask <role>: ` line in a card's text or detail names (console-api.md, What you
/// can do).
fn asked(p: &Post) -> Option<&str> {
    if p.sender != "yardd" {
        return None;
    }
    // A card's controls are in its detail (console-api.md, "One template
    // for every post `yardd` writes"); one written before is in its text.
    let detail = p.detail.as_deref().unwrap_or_default();
    p.text.lines().chain(detail.lines()).find_map(|l| {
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

/// An alert to the owner: its root's header carries Dismiss while it is owed, and "Dismissed"
/// once the owner dismissed it. A park cannot be dismissed.
fn alert(th: &Topic) -> bool {
    let root = th.posts.first();
    root.is_some_and(|r| r.kind == "alert")
        && th.to.as_deref() == Some("owner")
        && th.kind != "park"
}

/// The owner dismissed the thread: the console wrote its event in it.
fn dismissed(th: &Topic) -> bool {
    th.posts
        .iter()
        .any(|p| p.kind == "event" && p.sender == "owner" && p.text == DISMISSED)
}

/// At the right end of post `p`'s header, when it is the root of an alert to the owner: Dismiss,
/// what its write came to, or "Dismissed".
pub(super) fn header(t: &Thread, p: &Post, k: &Kit) -> Option<El> {
    let Read::Ready(th) = &t.read else {
        return None;
    };
    if th.posts.first().map(|r| r.id) != Some(p.id) || !alert(th) {
        return None;
    }
    let key = format!("dismiss-{}", th.id);
    let words = |w: &str, c| {
        text(w.to_owned())
            .font(k.ty.small)
            .color(c)
            .key(key.clone())
    };
    // A write out or refused outranks what a read of the thread shows: the event can land in
    // the thread before the write's answer does, and the answer may be a refusal.
    let pending = matches!(t.owner.dismiss, Header::Sending | Header::Failed(_));
    if !pending && (dismissed(th) || t.owner.dismiss == Header::Done) {
        return Some(words("Dismissed", k.c.text_faint));
    }
    if !pending && !owed(th) {
        return None;
    }
    let id = th.id;
    let (said, colour) = match &t.owner.dismiss {
        Header::Ready => ("Dismiss".to_owned(), k.c.text_accent),
        Header::Sending => ("Dismissing\u{2026}".to_owned(), k.c.text_faint),
        Header::Failed(why) => (why.clone(), k.c.danger.fg),
        Header::Done => unreachable!(),
    };
    let busy = t.owner.dismiss == Header::Sending;
    Some(
        text(said.clone())
            .font(k.ty.small_medium)
            .color(colour)
            .wrap()
            .min_w(0.0)
            .key(key)
            .role("button")
            .label(said)
            .disabled(busy)
            .on_press(move |st: &mut State| dismiss_thread(st, id)),
    )
}

fn effect(words: String, k: &Kit) -> El {
    text(words)
        .font(k.ty.small)
        .color(k.c.text_muted)
        .wrap()
        .w_full()
}

/// A card's button. Its label wraps at a large text size: a post's swipe row clips what runs
/// past the post's side.
fn control(label: String, key: String, press: impl Fn(&mut State) + 'static, k: &Kit) -> El {
    row().min_w(0.0).child(
        super::wrapping(label, k, |b| {
            b.variant(ButtonVariant::Outline).on_press(press)
        })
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
    if ask.is_none() && park.is_none() {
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
        let press = move |st: &mut State| ask_role(st, &role, &quote);
        out = out
            .child(control(label, format!("ask-{}", p.id), press, k))
            .child(effect(ASK.into(), k));
    }
    if let Some(ticket) = park {
        let id = th.id;
        let plain = matches!(th.park_offer.as_deref(), None | Some("plain"));
        if plain {
            let ticket = ticket.to_owned();
            let press = move |st: &mut State| sheet(st, id, &ticket, Which::Unpark);
            out = out
                .child(control(
                    "Let it continue".into(),
                    format!("continue-{}", p.id),
                    press,
                    k,
                ))
                .child(effect(CONTINUE.into(), k));
        } else {
            out = out.child(effect(cannot(ticket, th.park_offer.as_deref()), k));
            if th.park_offer.as_deref() == Some("push") {
                let ticket = ticket.to_owned();
                let press = move |st: &mut State| sheet(st, id, &ticket, Which::Ruling);
                out = out
                    .child(control(
                        "Send back without the workflow change".into(),
                        format!("send-back-{}", p.id),
                        press,
                        k,
                    ))
                    .child(effect(SEND_BACK.into(), k));
            }
        }
        let ticket = ticket.to_owned();
        let press = move |st: &mut State| sheet(st, id, &ticket, Which::Move);
        out = out
            .child(control(
                "Hand to a role".into(),
                format!("hand-{}", p.id),
                press,
                k,
            ))
            .child(effect(HAND.into(), k));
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
fn ask_role(st: &mut State, role: &str, quote: &str) {
    // A thread drawn over the main column would hide the role's page and its box.
    super::uncover_main(st);
    channel::open(st, Place::Role(role.to_owned()));
    if let Some((_, Screen::Channel(c))) = st.screens.last_mut() {
        c.draft.quote(quote);
    }
}

/// The ticket sheet over the thread, which it reads again once its write is taken.
fn sheet(st: &mut State, thread: u64, ticket: &str, which: Which) {
    let open = st.nav.entries().to_vec();
    let page = st.conversation_screens().find_map(|(i, s)| match s {
        Screen::Thread(t) if t.id == thread && open.contains(i) => Some(*i),
        _ => None,
    });
    if let Some(page) = page {
        ticket_sheet::open(st, page, ticket.to_owned(), which);
    }
}

/// The ticket sheet's write over thread screen `page` was taken: the card says so, and the
/// thread reads again.
pub(super) fn sheet_landed(st: &mut State, page: u64, said: &str) {
    let id = match st.conversation_screens_mut().find(|(i, _)| *i == page) {
        Some((_, Screen::Thread(t))) => {
            t.owner.line = Some(said.to_owned());
            t.id
        }
        _ => return,
    };
    super::thread::refresh(st, id);
}

pub(super) type Land = Arc<dyn Fn(&mut State, Result<String, WriteError>) + Send + Sync>;

/// Sends the dismiss of `topics`, and once more after a sign-in when the console asks for one.
pub(super) fn send(st: &mut State, topics: Vec<u64>, land: Land, again: bool) {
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

/// The header's Dismiss: sends the write, or after a refusal reads "Dismiss" again.
fn dismiss_thread(st: &mut State, id: u64) {
    let Some(t) = super::thread::find(st, id) else {
        return;
    };
    match t.owner.dismiss {
        Header::Ready => t.owner.dismiss = Header::Sending,
        Header::Failed(_) => return t.owner.dismiss = Header::Ready,
        Header::Sending | Header::Done => return,
    }
    let land: Land = Arc::new(move |st, answer| {
        let ok = answer.is_ok();
        if let Some(t) = super::thread::find(st, id) {
            t.owner.dismiss = match answer {
                Ok(_) => Header::Done,
                Err(e) => Header::Failed(e.line()),
            };
        }
        if ok {
            super::thread::refresh(st, id);
            home::refresh(st);
        }
    });
    send(st, vec![id], land, false);
}

#[cfg(test)]
#[path = "owner_cards_tests.rs"]
mod tests;
