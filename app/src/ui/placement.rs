//! Choosing a role's default machine, placing a thread that has not started and moving one
//! (yard/docs/design/app.md, Role machines): the controls' dialog, its signed writes and the
//! read-back after one that got no answer. Edit for: these. The server decides what is allowed.

use std::sync::Arc;

use rune::{El, Tx, col, el, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit};

use super::{Screen, State, thread};
use crate::client::machines::{InThread, Machines, subject};
use crate::client::picture::WriteError;
use crate::client::role_placement::{self, Move, Outcome};
use crate::client::{Fetch, ReadError, roles, system};

/// A configured machine: the name a request sends, the name the reads show, and whether it
/// answers.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Choice {
    key: String,
    name: String,
    connected: bool,
}

/// The configured machines; empty while they are not known.
pub(super) type Choices = Arc<[Choice]>;

/// With one machine there is nothing to choose.
pub(super) fn offers(choices: &Choices) -> bool {
    choices.len() > 1
}

#[derive(Default)]
pub(super) struct Placement {
    /// The console they were read from, and what it listed.
    hosts: Option<(String, Choices)>,
    reading: bool,
    /// The last read of them failed: asked again on the next tick.
    failed: bool,
    ask: Option<Ask>,
    /// Tells one dialog from the next: an answer to a closed one changes nothing in it.
    seq: u64,
    /// The writes whose outcome is not known, kept when the dialog closes: nothing more is sent
    /// for one until it is answered or what it was to change is read back.
    unanswered: Vec<Unanswered>,
}

struct Unanswered {
    key: Key,
    /// Its answer is still awaited.
    flying: bool,
}

/// The console, role and target a write is for.
type Key = (String, String, Target);

/// What the dialog changes.
#[derive(Clone, PartialEq)]
enum Target {
    Default,
    /// The thread of this root post.
    Thread(u64),
}

struct Ask {
    seq: u64,
    origin: String,
    role: String,
    /// Each role and its machine, to choose from while `role` is not chosen.
    roles: Vec<(String, String)>,
    target: Target,
    /// The machine shown as current.
    current: String,
    /// The thread has a saved machine, so choosing another is a move.
    placed: bool,
    /// The current machine is unreachable.
    lost: bool,
    /// The server's confirmation of the move asked for, not sent again until confirmed.
    confirm: Option<(Request, Vec<String>)>,
    /// What the server said it did.
    done: Option<String>,
    note: Option<String>,
    acting: bool,
    /// A write got no answer and the state is not read back yet: nothing may be sent.
    unread: bool,
}

impl Ask {
    fn key(&self) -> Key {
        (self.origin.clone(), self.role.clone(), self.target.clone())
    }
}

#[derive(Clone)]
struct Request {
    host: String,
    abandon: bool,
}

/// What a thread's role is on, as its read says.
fn standing(m: &InThread, choices: &[Choice]) -> (String, bool, bool) {
    let placed = m.saved_override.is_some();
    let current = m
        .saved_override
        .as_ref()
        .or(m.selected_host.as_ref())
        .cloned()
        .unwrap_or_else(|| {
            if m.hosts.is_empty() {
                "unknown"
            } else {
                "not placed yet"
            }
            .into()
        });
    let unheard = |s: &Machines| {
        s.state.as_deref() == Some("unknown")
            && s.blocking_reason
                .as_deref()
                .is_some_and(|r| r.starts_with("machine unreachable"))
    };
    let lost = placed
        && (m.sessions.iter().any(|s| unheard(&s.machines))
            || choices.iter().any(|c| c.name == current && !c.connected));
    (current, placed, lost)
}

/// Opens the choice of `role`'s default machine.
pub(super) fn open_default(st: &mut State, role: &str, current: &str) {
    open(
        st,
        role,
        Target::Default,
        (current.to_owned(), false, false),
    );
}

/// Opens the list of the roles of the thread of root post `id` and their machines.
pub(super) fn open_thread(st: &mut State, id: u64) {
    let Some(t) = thread::find(st, id) else {
        return;
    };
    let thread::Read::Ready(read) = &t.read else {
        return;
    };
    let roles = read
        .role_machines
        .iter()
        .map(|m| (m.role.clone(), standing(m, &t.choices).0))
        .collect();
    open(st, "", Target::Thread(id), Default::default());
    if let Some(a) = &mut st.placement.ask {
        a.roles = roles;
    }
}

/// Opens the choice of `role`'s machine for that thread.
fn open_role(st: &mut State, id: u64, role: &str) {
    let Some(t) = thread::find(st, id) else {
        return;
    };
    let thread::Read::Ready(read) = &t.read else {
        return;
    };
    let Some(m) = read.role_machines.iter().find(|m| m.role == role) else {
        return;
    };
    let standing = standing(m, &t.choices);
    open(st, role, Target::Thread(id), standing);
}

/// Whether a thread's menu offers its roles' machines.
pub(super) fn offered(read: &crate::client::thread::Thread, choices: &Choices) -> bool {
    offers(choices) && !read.role_machines.is_empty()
}

fn open(st: &mut State, role: &str, target: Target, (current, placed, lost): (String, bool, bool)) {
    let Some(origin) = st.kept() else { return };
    st.placement.seq += 1;
    st.placement.ask = Some(Ask {
        seq: st.placement.seq,
        origin,
        role: role.to_owned(),
        roles: Vec::new(),
        target,
        current,
        placed,
        lost,
        confirm: None,
        done: None,
        note: None,
        acting: false,
        unread: false,
    });
    held_back(st);
}

/// Holds the dialog back when the last write for its role and target has no outcome yet: waits
/// for one still awaited, else reads the state back.
fn held_back(st: &mut State) {
    let Some(a) = &mut st.placement.ask else {
        return;
    };
    let key = a.key();
    let Some(u) = st.placement.unanswered.iter().find(|u| u.key == key) else {
        return;
    };
    a.unread = true;
    if u.flying {
        a.acting = true;
        a.note = Some("Waiting for Yard to answer the last send".into());
    } else {
        read_back(st);
    }
}

fn cancel(st: &mut State) {
    st.placement.ask = None;
}

/// Escape shuts the dialog. Returns whether it did.
pub(super) fn escape(st: &mut State) -> bool {
    st.placement.ask.take().is_some()
}

fn asked(st: &mut State, seq: u64) -> Option<&mut Ask> {
    st.placement.ask.as_mut().filter(|a| a.seq == seq)
}

/// Gives the screens that draw the controls the machines, reading them when one first needs them.
pub(super) fn sync(st: &mut State) -> bool {
    let Some(origin) = st.kept() else {
        return false;
    };
    let held = st
        .placement
        .hosts
        .as_ref()
        .filter(|(o, _)| *o == origin)
        .map(|(_, c)| Arc::clone(c));
    let (mut wanted, mut changed) = (false, false);
    for (_, screen) in &mut st.screens {
        let choices = match screen {
            Screen::Thread(t) if matches!(&t.read, thread::Read::Ready(r) if !r.role_machines.is_empty()) => {
                &mut t.choices
            }
            Screen::Sheet(s) if s.has_machines() => &mut s.choices,
            _ => continue,
        };
        wanted = true;
        if let Some(held) = &held
            && choices != held
        {
            *choices = Arc::clone(held);
            changed = true;
        }
    }
    if wanted && held.is_none() && !st.placement.failed {
        read_hosts(st, origin);
    }
    changed
}

/// The periodic reads' turn: a failed read of the machines is made again, and they are read
/// again while the dialog is open.
pub(super) fn tick(st: &mut State) -> bool {
    st.placement.failed = false;
    if st.placement.ask.is_some()
        && let Some(origin) = st.kept()
    {
        read_hosts(st, origin);
        return true;
    }
    false
}

fn read_hosts(st: &mut State, origin: String) {
    if st.placement.reading {
        return;
    }
    st.placement.reading = true;
    let from = origin.clone();
    let started = super::run(
        st,
        move |f| system::get(f, &from),
        move |st, answer: Result<system::System, ReadError>, _| {
            st.placement.reading = false;
            let Ok(read) = answer else {
                st.placement.failed = true;
                return;
            };
            // Only a configured machine says what roles can do on it.
            let choices: Choices = read
                .hosts
                .iter()
                .filter(|h| h.role_readiness.is_some())
                .map(|h| Choice {
                    key: h.name.clone(),
                    name: h.shown().to_owned(),
                    connected: h.connected,
                })
                .collect();
            st.placement.hosts = Some((origin, choices));
        },
    );
    if !started {
        st.placement.reading = false;
        st.placement.failed = true;
    }
}

/// Sends `request` once. `confirm` when the owner confirmed what the server said of it;
/// `again` after a sign-in.
fn send(st: &mut State, request: Request, confirm: bool, again: bool) {
    let Some(a) = st.placement.ask.as_mut() else {
        return;
    };
    if a.acting || a.unread {
        return;
    }
    a.acting = true;
    a.note = None;
    let (seq, origin, role) = (a.seq, a.origin.clone(), a.role.clone());
    let (on, moving) = match a.target {
        Target::Default => (None, false),
        Target::Thread(id) => (Some(format!("topic:{id}")), a.placed),
    };
    let key = a.key();
    st.placement.unanswered.push(Unanswered {
        key: key.clone(),
        flying: true,
    });
    let passkey = Arc::clone(&st.passkey);
    let sent = request.clone();
    let work = move |fetch: &dyn Fetch| {
        role_placement::send(
            fetch,
            &*passkey,
            &origin,
            &role,
            &sent.host,
            on.as_deref(),
            moving.then_some(Move {
                abandon_lost: sent.abandon,
                confirm,
            }),
        )
    };
    let then = request.clone();
    let of = key.clone();
    let started = super::run(st, work, move |st, answer, _: &mut Tx| {
        let seq = answered(st, seq, &of, &answer);
        done(st, seq, then, confirm, answer, again)
    });
    if !started {
        let answer = Err(WriteError::NoAnswer);
        let seq = answered(st, seq, &key, &answer);
        done(st, seq, request, confirm, answer, again);
    }
}

/// Keeps `key`'s write as unanswered when no answer came, and drops it otherwise. A write the
/// server took reads the screen again, its dialog open or not. Returns the dialog the answer is
/// for: one opened for `key` since `seq` sent it, and waiting, else `seq`.
fn answered(st: &mut State, seq: u64, key: &Key, answer: &Result<Outcome, WriteError>) -> u64 {
    let held = &mut st.placement.unanswered;
    if matches!(answer, Err(WriteError::NoAnswer)) {
        for u in held.iter_mut().filter(|u| u.key == *key) {
            u.flying = false;
        }
    } else {
        held.retain(|u| u.key != *key);
    }
    if matches!(answer, Ok(Outcome::Done(_))) {
        refresh(st, key);
    }
    // The dialog that sent it is never held back while it waits.
    match &mut st.placement.ask {
        Some(a) if a.key() == *key && a.unread => {
            (a.unread, a.note) = (false, None);
            a.seq
        }
        _ => seq,
    }
}

fn done(
    st: &mut State,
    seq: u64,
    request: Request,
    confirm: bool,
    answer: Result<Outcome, WriteError>,
    again: bool,
) {
    let Some(a) = asked(st, seq) else { return };
    a.acting = false;
    match answer {
        Ok(Outcome::Done(words)) => {
            a.confirm = None;
            a.done = Some(words);
        }
        Ok(Outcome::Confirm(reasons)) => a.confirm = Some((request, reasons)),
        Err(WriteError::SignIn) if !again => {
            let then: super::signin::Again = Box::new(move |st, signed| {
                if asked(st, seq).is_none() {
                } else if signed {
                    send(st, request, confirm, true);
                } else if let Some(a) = asked(st, seq) {
                    a.note = Some(WriteError::SignIn.line());
                }
            });
            super::signin::refused(st, then);
        }
        Err(WriteError::NoAnswer) => {
            a.confirm = None;
            a.unread = true;
            read_back(st);
        }
        Err(WriteError::Refused(why)) => {
            a.confirm = None;
            a.note = Some(why);
        }
        Err(e) => a.note = Some(e.line()),
    }
}

/// Reads the sheet or thread that shows what `key`'s write changed again.
fn refresh(st: &mut State, (_, role, target): &Key) {
    match target {
        Target::Default => super::sheet::refresh(st, role),
        Target::Thread(id) => thread::refresh(st, *id),
    }
}

/// What the server holds now: the machine, whether it is saved for the thread, whether it is
/// unreachable, and the words for it.
type Held = (String, bool, bool, String);

/// Reads what the unanswered write was to change. Only once it is read may anything be sent.
fn read_back(st: &mut State) {
    let Some(a) = st.placement.ask.as_mut() else {
        return;
    };
    a.acting = true;
    a.note = Some("Yard did not answer. Checking whether it took this".into());
    let (seq, origin, role, target) = (a.seq, a.origin.clone(), a.role.clone(), a.target.clone());
    let choices = st
        .placement
        .hosts
        .as_ref()
        .map(|(_, c)| Arc::clone(c))
        .unwrap_or_default();
    let work = move |fetch: &dyn Fetch| -> Option<Held> {
        match target {
            Target::Default => {
                let m = roles::get(fetch, &origin, &role).ok()?.machines?;
                let host = m.default_host?;
                let words = format!("The default machine is {host}");
                Some((host, false, false, words))
            }
            Target::Thread(id) => {
                let read = crate::client::thread::get(fetch, &origin, id).ok()?;
                let m = read.role_machines.iter().find(|m| m.role == role)?;
                let (current, placed, lost) = standing(m, &choices);
                let stopping = m
                    .sessions
                    .iter()
                    .any(|s| s.machines.state.as_deref() == Some("stop pending"));
                let mut words = format!("{} is on {current}", subject(&format!("topic:{id}")));
                if stopping {
                    words.push_str(", stop pending");
                }
                Some((current, placed, lost, words))
            }
        }
    };
    let started = super::run(st, work, move |st, held: Option<Held>, _: &mut Tx| {
        landed(st, seq, held)
    });
    if !started {
        landed(st, seq, None);
    }
}

fn landed(st: &mut State, seq: u64, held: Option<Held>) {
    let Some(a) = asked(st, seq) else { return };
    a.acting = false;
    let Some((current, placed, lost, words)) = held else {
        a.note = Some("Yard did not answer, and what it holds could not be read".into());
        return;
    };
    (a.current, a.placed, a.lost, a.unread) = (current, placed, lost, false);
    a.note = Some(format!("Yard did not answer. It now says: {words}"));
    let key = a.key();
    st.placement.unanswered.retain(|u| u.key != key);
    refresh(st, &key);
}

/// The dialog, over the sheet or thread it was opened from.
pub(super) fn layer(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let Some(a) = &st.placement.ask else { return };
    let choices = st
        .placement
        .hosts
        .as_ref()
        .filter(|(o, _)| *o == a.origin)
        .map(|(_, c)| Arc::clone(c))
        .unwrap_or_default();
    let role = super::home::name(&a.role);
    let title = match (&a.target, a.placed) {
        _ if !a.roles.is_empty() => "Machine".into(),
        (Target::Default, _) => format!("Default machine for {role}"),
        (Target::Thread(_), false) => format!("Machine for {role}"),
        (Target::Thread(_), true) => format!("Move {role}"),
    };
    let line = |words: String, key: String| {
        text(words)
            .font(k.ty.ui)
            .color(k.c.text_base)
            .wrap()
            .w_full()
            .key(key)
    };
    let mut body = col().w_full().gap(8.0).px(16.0).pb(16.0);
    let busy = a.acting || a.unread;
    if let (Target::Thread(id), false) = (&a.target, a.roles.is_empty()) {
        for (r, current) in &a.roles {
            let (id, role) = (*id, r.clone());
            body = body.child(
                Button::new(format!("{}: {current}", super::home::name(r)))
                    .on_press(move |st: &mut State| open_role(st, id, &role))
                    .build(k)
                    .key(format!("placement-role-{r}")),
            );
        }
    } else if let Some(words) = &a.done {
        body = body.child(line(words.clone(), "placement-done".into()));
    } else if let Some((request, reasons)) = &a.confirm {
        for (n, r) in reasons.iter().enumerate() {
            body = body.child(line(r.clone(), format!("placement-reason-{n}")));
        }
        body = body.child(line(
            "A move starts a fresh session and transfers no files.".into(),
            "placement-fresh".into(),
        ));
        if request.abandon {
            body = body.child(line(
                format!(
                    "{} is unreachable. Its code may still run there.",
                    a.current
                ),
                "placement-lost".into(),
            ));
        }
        let go = request.clone();
        body = body.child(
            Button::new(if request.abandon {
                "Abandon and move"
            } else {
                "Move"
            })
            .variant(ButtonVariant::Contrast)
            .disabled(busy)
            .on_press(move |st: &mut State| send(st, go.clone(), true, false))
            .build(k)
            .key("placement-confirm"),
        );
    } else {
        for c in choices.iter() {
            let current = c.name == a.current && (a.placed || a.target == Target::Default);
            let words = if c.name == a.current {
                format!("{} (current)", c.name)
            } else {
                c.name.clone()
            };
            let request = Request {
                host: c.key.clone(),
                abandon: false,
            };
            body = body.child(
                Button::new(words)
                    .disabled(busy || current)
                    .on_press(move |st: &mut State| send(st, request.clone(), false, false))
                    .build(k)
                    .key(format!("placement-to-{}", c.key)),
            );
        }
        if a.lost {
            body = body
                .child(el().w_full().h(1.0).fill(k.c.border_muted))
                .child(line(
                    format!(
                        "{} is unreachable. Giving it up as lost does not wait for it, and its \
                         code may still run there.",
                        a.current
                    ),
                    "placement-lost".into(),
                ));
            for c in choices.iter().filter(|c| c.name != a.current) {
                let request = Request {
                    host: c.key.clone(),
                    abandon: true,
                };
                body = body.child(
                    Button::new(format!("Abandon {} and move to {}", a.current, c.name))
                        .disabled(busy)
                        .on_press(move |st: &mut State| send(st, request.clone(), false, false))
                        .build(k)
                        .key(format!("placement-abandon-{}", c.key)),
                );
            }
        }
    }
    if let Some(note) = &a.note {
        body = body.child(
            text(note.clone())
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .w_full()
                .key("placement-note"),
        );
    }
    if a.unread && !a.acting {
        body = body.child(
            Button::new("Check again")
                .on_press(read_back)
                .build(k)
                .key("placement-check"),
        );
    }
    body = body.child(
        Button::new(if a.done.is_some() { "Close" } else { "Cancel" })
            .on_press(cancel)
            .build(k)
            .key("placement-cancel"),
    );
    Dialog::new("placement", title)
        .open(true)
        .width(width.min(400.0) - 32.0)
        .fit()
        .close_button(false)
        .click_outside(false)
        .child(body)
        .on_close(cancel)
        .build(k, layer);
}

#[cfg(test)]
mod tests;
