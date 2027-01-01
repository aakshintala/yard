//! A channel's Settings (app.md, "A channel's Settings"): the New channel form filled with the
//! channel's name and scope, opened from its ⋯ menu. Save is off until something changed, and
//! sends `POST /api/works/{slug}` with only that, as a session write (`client::works`). A refusal
//! shows the console's words in the sheet. After a send that got no answer the nav is read: a
//! channel that already holds the change closes the sheet. The slug never changes and is not shown.

use std::sync::Arc;

use rune::TextEdit;

use super::{NewChannel, find, one_line};
use crate::client::picture::WriteError;
use crate::client::works::{self, Change};
use crate::client::{Fetch, nav};
use crate::ui::{Screen, State, channel, home, places};

/// The channel edited, as it was when the sheet opened.
pub(super) struct Edit {
    slug: String,
    name: String,
    scope: String,
    answers: Option<String>,
}

/// Opens the Settings of the channel `slug` over the screen drawn, from the newest nav that has
/// it: Home's, else the open page's.
pub(in crate::ui) fn open(st: &mut State, slug: &str) {
    let found = |nav: &nav::Nav| nav.works.iter().any(|w| w.slug == slug);
    let nav = home::nav_now(st).filter(|nav| found(nav)).or_else(|| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => c.nav.as_ref().filter(|nav| found(nav)),
            _ => None,
        })
    });
    let Some(nav) = nav else { return };
    let Some(work) = nav.works.iter().find(|w| w.slug == slug).cloned() else {
        return;
    };
    let roles = super::roles(Some(nav));
    let sheet = NewChannel {
        name: TextEdit::new(work.name.clone()),
        scope: TextEdit::new(work.scope.clone()),
        answers: work.answers.clone(),
        roles,
        picking_answers: false,
        busy: false,
        line: None,
        unanswered: None,
        edit: Some(Edit {
            slug: work.slug,
            name: work.name,
            scope: work.scope,
            answers: work.answers,
        }),
    };
    crate::ui::push(st, Screen::NewChannel(sheet));
}

/// What the sheet would change of the channel `of`.
pub(super) fn change(s: &NewChannel, of: &Edit) -> Change {
    let typed = |edit: &TextEdit, was: &str| {
        let now = edit.text.trim();
        (now != was.trim()).then(|| now.to_owned())
    };
    Change {
        name: typed(&s.name, &of.name),
        scope: typed(&s.scope, &of.scope),
        answers: (s.answers != of.answers).then(|| s.answers.clone()),
    }
}

/// What a save came to.
enum Outcome {
    Saved,
    Failed(WriteError),
    /// The write got no answer and the read after it got none either.
    Maybe,
}

/// The write, and after one that got no answer a read of the channel to tell whether it arrived.
fn send(fetch: &dyn Fetch, origin: &str, slug: &str, change: &Change) -> Outcome {
    match works::edit(fetch, origin, slug, change) {
        Ok(()) => Outcome::Saved,
        Err(WriteError::NoAnswer) => match nav::get(fetch, origin) {
            Ok(nav) => match nav.works.iter().find(|w| w.slug == slug) {
                Some(w) if change.is_in(w) => Outcome::Saved,
                _ => Outcome::Failed(WriteError::NoAnswer),
            },
            Err(_) => Outcome::Maybe,
        },
        Err(e) => Outcome::Failed(e),
    }
}

/// What is sent: the channel and what changes of it.
struct Sent {
    slug: String,
    change: Change,
}

/// Save: New channel's own checks of the fields that changed, then the write.
pub(super) fn save(st: &mut State) {
    let id = *st.nav.top();
    let Some(s) = find(st, id).filter(|s| !s.busy) else {
        return;
    };
    let Some(of) = &s.edit else { return };
    let (slug, change) = (of.slug.clone(), change(s, of));
    if change == Change::default() {
        return;
    }
    if change.name.as_ref().is_some_and(|n| !one_line(n)) {
        s.line = Some("Give it a name of one line".into());
        return;
    }
    if change.scope.as_ref().is_some_and(|n| !one_line(n)) {
        s.line = Some("Say in one line what belongs in it".into());
        return;
    }
    s.busy = true;
    s.line = Some("Sending".into());
    dispatch(st, id, Arc::new(Sent { slug, change }), false);
}

/// Sends `sent`, and once more after a sign-in when the console asks for one.
fn dispatch(st: &mut State, id: u64, sent: Arc<Sent>, again: bool) {
    let no_answer = |st: &mut State| {
        if let Some(s) = find(st, id) {
            s.busy = false;
            s.line = Some(WriteError::NoAnswer.line());
        }
    };
    let Some(origin) = st.kept() else {
        return no_answer(st);
    };
    let held = Arc::clone(&sent);
    let started = crate::ui::run(
        st,
        move |f| send(f, &origin, &held.slug, &held.change),
        move |st, outcome, _tx| {
            // As New channel: only the sheet that sent it, open and on top, may ask for a sign-in.
            let asking = *st.nav.top() == id && find(st, id).is_some();
            match outcome {
                Outcome::Failed(WriteError::SignIn) if !again && asking => {
                    let then: crate::ui::signin::Again = Box::new(move |st, signed| {
                        if signed && find(st, id).is_some() {
                            dispatch(st, id, sent, true);
                        } else if let Some(s) = find(st, id) {
                            s.busy = false;
                            s.line = Some(WriteError::SignIn.line());
                        }
                    });
                    crate::ui::signin::refused(st, then);
                }
                outcome => landed(st, id, &sent, outcome),
            }
        },
    );
    if !started {
        no_answer(st);
    }
}

/// A saved change closes the sheet and shows on the channel's page, in the sidebar and at the top.
fn landed(st: &mut State, id: u64, sent: &Sent, outcome: Outcome) {
    let line = match outcome {
        Outcome::Saved => {
            let Sent { slug, change } = sent;
            home::edit_work(st, slug, change);
            channel::edited(st, slug, change);
            if let Some(name) = &change.name {
                places::renamed(st, slug, name);
            }
            home::refresh(st);
            if *st.nav.top() == id && find(st, id).is_some() {
                crate::ui::back(st);
            } else if let Some(s) = find(st, id) {
                // Another screen covers the sheet: it stays, holding what is now saved.
                s.busy = false;
                s.line = Some("Saved".into());
                if let Some(of) = &mut s.edit {
                    of.name = change.name.clone().unwrap_or_else(|| of.name.clone());
                    of.scope = change.scope.clone().unwrap_or_else(|| of.scope.clone());
                    if let Some(answers) = &change.answers {
                        of.answers.clone_from(answers);
                    }
                }
            }
            return;
        }
        Outcome::Failed(e) => e.line(),
        Outcome::Maybe => "Yard did not answer; the change may have been saved".into(),
    };
    if let Some(s) = find(st, id) {
        s.busy = false;
        s.line = Some(line);
    }
}

#[cfg(test)]
mod tests;
