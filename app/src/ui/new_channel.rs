//! New channel (app.md, "New channel"): the sheet the "+" beside Home's Channels heading opens,
//! with a name and a scope, the one line saying what belongs in the channel. It sends
//! `POST /api/works` (`client::works`) as a session write. A refusal shows the console's words in
//! the sheet; a channel opened closes the sheet, joins Home's list and is opened.
//!
//! The same form filled with a channel's values is its Settings (`new_channel/edit.rs`).

pub(super) mod edit;

use std::sync::Arc;

use rune::{El, ScrollSpec, TextEdit, col, row};
use rune_kit::{Button, ButtonVariant, Kit, TextInput};

use super::channel::{self, Place};
use super::settings::{self, note};
use super::{Device, Screen, State, home};
use crate::client::picture::WriteError;
use crate::client::topics::Channel;
use crate::client::works::{self, Change};

pub(crate) struct NewChannel {
    pub(crate) name: TextEdit,
    pub(crate) scope: TextEdit,
    answers: Option<String>,
    roles: Vec<(String, String, bool)>,
    picking_answers: bool,
    pub(crate) busy: bool,
    /// What the console or the sheet said of the last press.
    pub(crate) line: Option<String>,
    /// What the last post that got no answer sent, or the one that made the channel while another
    /// screen covered the sheet: an Open for that same slug reads the channel back first and opens
    /// it under the name first sent. Editing the name to another slug makes it a new request
    /// (D-309-1).
    unanswered: Option<Values>,
    /// The channel whose settings these are; `None` opens a new one.
    edit: Option<edit::Edit>,
}

/// What a post sends, and so what the channel it makes holds.
#[derive(Clone)]
struct Values {
    name: String,
    scope: String,
    answers: Option<String>,
}

/// One press of Open: what it sends, and what the first send for the same slug sent when that one
/// got no answer.
#[derive(Clone)]
struct Sent {
    now: Values,
    first: Option<Values>,
}

/// Opens the sheet over the screen drawn.
pub(crate) fn open(st: &mut State) {
    let roles = roles(home::nav_now(st));
    let sheet = NewChannel {
        name: TextEdit::default(),
        scope: TextEdit::default(),
        answers: None,
        roles,
        picking_answers: false,
        busy: false,
        line: None,
        unanswered: None,
        edit: None,
    };
    super::push(st, Screen::NewChannel(sheet));
}

fn roles(nav: Option<&crate::client::nav::Nav>) -> Vec<(String, String, bool)> {
    let Some(nav) = nav else {
        return Vec::new();
    };
    let names = nav.display_names();
    nav.role_ids()
        .into_iter()
        .map(|id| {
            (
                id.to_owned(),
                names.get(id).cloned().unwrap_or_else(|| id.to_owned()),
                nav.roles
                    .get(id)
                    .is_some_and(|r| r.takes_activations == Some(false)),
            )
        })
        .collect()
}

/// The sheet `id`, while it is still open: a late answer belongs to the sheet that sent it, not
/// to whatever screen is on top by then.
fn find(st: &mut State, id: u64) -> Option<&mut NewChannel> {
    if !st.nav.entries().contains(&id) {
        return None;
    }
    match st.screens.iter_mut().find(|(i, _)| *i == id) {
        Some((_, Screen::NewChannel(s))) => Some(s),
        _ => None,
    }
}

#[cfg(test)]
thread_local! {
    /// How many answers `landed` has handled on this thread; lets a test wait for one.
    static DONE: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// What a send came to.
enum Outcome {
    /// The channel `slug` exists: made by this send, or `found` as an earlier one made it.
    Made { slug: String, found: bool },
    /// Not made, and the console's answer says why.
    Failed(WriteError),
    /// Not made as far as a read-back can tell, but the post got no answer: Open reads back first.
    NotSent,
    /// The post got no answer and the read-back got none either.
    Maybe,
}

type Job = Arc<dyn Fn(&dyn crate::client::Fetch, &str) -> Outcome + Send + Sync>;

/// The console's `oneLine`: not empty, no line break, at most 140 UTF-8 bytes.
fn one_line(s: &str) -> bool {
    !s.is_empty() && !s.contains('\n') && s.len() <= 140
}

/// What reading the channel back by its slug found.
enum Found {
    Yes,
    No,
    Unknown,
}

/// Reads the channel back by its slug (`GET /api/works/{slug}/shelf`: 200 when it exists, 404
/// when not; D-309-1).
fn read_back(fetch: &dyn crate::client::Fetch, origin: &str, slug: &str) -> Found {
    if slug.is_empty() {
        return Found::No;
    }
    match fetch.get(&format!("{origin}/api/works/{slug}/shelf")) {
        Ok(a) if a.status == 200 => Found::Yes,
        Ok(a) if a.status == 404 => Found::No,
        _ => Found::Unknown,
    }
}

/// The post, with the read-back rule of D-309-1: after a send that got no answer the read-back
/// comes first (found: opens it), then the post, whose 409 opens the channel too; a post that gets
/// no answer is read back to tell whether it arrived.
fn send(fetch: &dyn crate::client::Fetch, origin: &str, sent: &Sent) -> Outcome {
    let Values {
        name,
        scope,
        answers,
    } = &sent.now;
    let unanswered = sent.first.is_some();
    let slug = works::slug_of(name);
    let before = if unanswered {
        read_back(fetch, origin, &slug)
    } else {
        Found::No
    };
    if matches!(before, Found::Yes) {
        return Outcome::Made { slug, found: true };
    }
    match works::open(fetch, origin, name, scope, answers.as_deref(), unanswered) {
        Ok(opened) => Outcome::Made {
            slug: opened.slug,
            found: opened.found,
        },
        Err(WriteError::NoAnswer) => match read_back(fetch, origin, &slug) {
            // Not there before this post and there after it: this post made it.
            Found::Yes => Outcome::Made {
                slug,
                found: !matches!(before, Found::No),
            },
            Found::No => Outcome::NotSent,
            Found::Unknown => Outcome::Maybe,
        },
        Err(e) => Outcome::Failed(e),
    }
}

/// Open: the console's own checks before sending, as its form makes them, then the write.
fn confirm(st: &mut State) {
    let id = *st.nav.top();
    create_at(st, id);
}

fn create_at(st: &mut State, id: u64) {
    let Some(s) = find(st, id).filter(|s| !s.busy) else {
        return;
    };
    let name = s.name.text.trim().to_owned();
    let scope = s.scope.text.trim().to_owned();
    if !one_line(&name) {
        s.line = Some("Give it a name of one line".into());
        return;
    }
    if !one_line(&scope) {
        s.line = Some("Say in one line what belongs in it".into());
        return;
    }
    // A channel found by a retry is the one the first send made: it keeps what that one sent.
    let first = s
        .unanswered
        .clone()
        .filter(|v| works::slug_of(&v.name) == works::slug_of(&name));
    let answers = s.answers.clone();
    let sent = Sent {
        now: Values {
            name,
            scope,
            answers,
        },
        first,
    };
    s.busy = true;
    s.line = Some("Sending".into());
    let posted = sent.clone();
    let job: Job = Arc::new(move |f, o| send(f, o, &posted));
    dispatch(st, id, sent, job, false);
}

/// Sends `job`, and once more after a sign-in when the console asks for one.
fn dispatch(st: &mut State, id: u64, sent: Sent, job: Job, again: bool) {
    let Some(origin) = st.kept() else {
        return landed(st, id, sent, Outcome::Failed(WriteError::NoAnswer));
    };
    let held = Arc::clone(&job);
    let kept = sent.clone();
    let started = super::run(
        st,
        move |f| held(f, &origin),
        move |st, outcome, _| {
            // Only the sheet that sent the create, open and on top, may prompt for a sign-in: a
            // closed or covered sheet drops the answer and sends nothing again.
            let asking = *st.nav.top() == id && find(st, id).is_some();
            match outcome {
                Outcome::Failed(WriteError::SignIn) if !again && asking => {
                    let then: super::signin::Again = Box::new(move |st, signed| {
                        if signed && find(st, id).is_some() {
                            dispatch(st, id, sent, job, true);
                        } else {
                            landed(st, id, sent, Outcome::Failed(WriteError::SignIn));
                        }
                    });
                    super::signin::refused(st, then);
                }
                outcome => landed(st, id, sent, outcome),
            }
        },
    );
    if !started {
        landed(st, id, kept, Outcome::Failed(WriteError::NoAnswer));
    }
}

fn landed(st: &mut State, id: u64, sent: Sent, outcome: Outcome) {
    #[cfg(test)]
    DONE.with(|n| n.set(n.get() + 1));
    let on_top = *st.nav.top() == id;
    let Some(s) = find(st, id) else {
        // The sheet was closed before the answer: it opens and prompts nothing, and Home reads
        // its lists again for a channel that was made.
        if matches!(outcome, Outcome::Made { .. }) {
            home::refresh(st);
        }
        return;
    };
    s.busy = false;
    match outcome {
        Outcome::Made { slug, found } => {
            let Sent { now, first } = sent;
            let made = first.filter(|_| found).unwrap_or(now);
            if on_top {
                super::back(st);
                home::add_work(st, &slug, &made.name, &made.scope, made.answers.as_deref());
                home::refresh(st);
                channel::open(st, Place::Channel(Channel::Work(slug), made.name));
            } else {
                // Another screen covers the sheet: it opens nothing over that screen, and Open
                // finds the channel by its slug.
                s.unanswered = Some(made.clone());
                s.line = Some("The channel was made. Open opens it.".into());
                home::add_work(st, &slug, &made.name, &made.scope, made.answers.as_deref());
                home::refresh(st);
            }
        }
        Outcome::Failed(e) => s.line = Some(e.line()),
        Outcome::NotSent => {
            s.unanswered = Some(sent.first.unwrap_or(sent.now));
            s.line = Some(WriteError::NoAnswer.line());
        }
        Outcome::Maybe => {
            s.unanswered = Some(sent.first.unwrap_or(sent.now));
            s.line = Some("Yard did not answer; the channel may have been made".into());
        }
    }
}

/// A field's text, by `pick`, or `None` once its sheet has gone (t-1255). Found by kind, not as
/// the top screen: a screen opened over the sheet leaves its focused field in the tree until the
/// next frame.
fn field_edit(st: &mut State, pick: fn(&mut NewChannel) -> &mut TextEdit) -> Option<&mut TextEdit> {
    st.screens.iter_mut().rev().find_map(|(_, s)| match s {
        Screen::NewChannel(s) => Some(pick(s)),
        _ => None,
    })
}

pub(crate) fn view(s: &NewChannel, k: &Kit, back: bool, _device: &Device) -> El {
    let field =
        |edit: &TextEdit, label: &str, key: &str, pick: fn(&mut NewChannel) -> &mut TextEdit| {
            col().w_full().px(16.0).pt(8.0).child(
                TextInput::new(edit)
                    .selection_color(crate::ui::theme::selection(k))
                    .label(label)
                    .width(None)
                    .read_only(s.busy)
                    .on_edit_opt(move |st: &mut State| field_edit(st, pick))
                    .build(k)
                    .key(key.to_owned()),
            )
        };
    let mut body = col().w_full().pt(8.0).pb(16.0);
    if s.edit.is_none() {
        body = body.child(note(
            "Something that ends, such as a design being built. It holds threads.",
            k,
        ));
    }
    body = body
        .child(field(&s.name, "Name", "new-channel-name", |s| &mut s.name))
        .child(field(
            &s.scope,
            "Scope: one line saying what belongs in it",
            "new-channel-scope",
            |s| &mut s.scope,
        ));
    body = body.child(note("Who answers here", k));
    let mut options = vec![(None, "Nobody set".to_owned())];
    options.extend(s.roles.iter().map(|(id, name, unavailable)| {
        (
            Some(id.clone()),
            if *unavailable {
                format!("{name} · Not set up")
            } else {
                name.clone()
            },
        )
    }));
    if let Some(id) = &s.answers
        && !s.roles.iter().any(|(role, _, _)| role == id)
    {
        options.push((Some(id.clone()), format!("{id} · Not set up")));
    }
    let selected_label = options
        .iter()
        .find(|(id, _)| id == &s.answers)
        .map(|(_, label)| label.as_str())
        .unwrap_or("Nobody set");
    body = body.child(
        settings::choice(
            "channel-answers-picker".into(),
            &format!("Who answers here: {selected_label}"),
            false,
            k,
        )
        .on_press(|st: &mut State| {
            if let Screen::NewChannel(s) = st.top_mut()
                && !s.busy
            {
                s.picking_answers = !s.picking_answers;
            }
        }),
    );
    if s.picking_answers {
        for (id, label) in options {
            let selected = s.answers == id;
            let key = format!("channel-answers-{}", id.as_deref().unwrap_or("none"));
            body = body.child(settings::choice(key, &label, selected, k).on_press(
                move |st: &mut State| {
                    if let Screen::NewChannel(s) = st.top_mut()
                        && !s.busy
                    {
                        s.answers = id.clone();
                        s.picking_answers = false;
                    }
                },
            ));
        }
    }
    let (title, button) = match &s.edit {
        None => (
            "New channel",
            Button::new("Open")
                .variant(ButtonVariant::Contrast)
                .disabled(s.busy)
                .on_press(confirm)
                .build(k)
                .key("new-channel-open"),
        ),
        Some(of) => (
            "Settings",
            Button::new("Save")
                .variant(ButtonVariant::Contrast)
                .disabled(s.busy || edit::change(s, of) == Change::default())
                .on_press(edit::save)
                .build(k)
                .key("channel-save"),
        ),
    };
    body = body.child(row().px(16.0).pt(12.0).child(button));
    if let Some(l) = &s.line {
        body = body.child(note(l.clone(), k).key("new-channel-line"));
    }
    col()
        .key("new-channel")
        .w_full()
        .h_full()
        .child(settings::head(title, back, k))
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(body),
        )
}

#[cfg(test)]
mod tests;
