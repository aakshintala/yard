//! A channel's Settings (app.md, "A channel's Settings"): the New channel form filled with the
//! channel's name, scope and keeper, opened from its ⋯ menu. Save is off until something changed,
//! and sends `POST /api/works/{slug}` with only that (`client::works`). A refusal shows the
//! console's words in the sheet. After a send that got no answer the nav is read: a channel that
//! already holds the change closes the sheet. The slug never changes and is not shown.

use std::sync::Arc;

use rune::{LiveRegion, TextEdit, Tx};

use super::{NewChannel, find, one_line};
use crate::client::picture::WriteError;
use crate::client::works::{self, Change, Saved};
use crate::client::{Fetch, nav};
use crate::ui::{Screen, State, channel, home, places, rail};

/// The channel edited, as it was when the sheet opened.
pub(super) struct Edit {
    slug: String,
    name: String,
    scope: String,
    keeper: Option<String>,
}

/// Opens the Settings of the channel `slug` over the screen drawn, from the newest nav that has
/// it: Home's, else the open page's.
pub(in crate::ui) fn open(st: &mut State, slug: &str) {
    let found = |nav: &nav::Nav| nav.works.iter().find(|w| w.slug == slug).cloned();
    let work = home::nav_now(st).and_then(found).or_else(|| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => c.nav.as_ref().and_then(found),
            _ => None,
        })
    });
    let Some(work) = work else { return };
    let mut roles = home::role_names(st);
    // A keeper the nav no longer names is still the channel's, and is shown as picked.
    if let Some(keeper) = work.keeper.as_ref().filter(|k| !roles.contains(k)) {
        roles.push(keeper.clone());
    }
    let sheet = NewChannel {
        name: TextEdit::new(work.name.clone()),
        scope: TextEdit::new(work.scope.clone()),
        roles: roles
            .into_iter()
            .map(|r| {
                let name = home::name(&r);
                (r, name)
            })
            .collect(),
        keeper: work.keeper.clone(),
        busy: false,
        line: None,
        unanswered: None,
        edit: Some(Edit {
            slug: work.slug,
            name: work.name,
            scope: work.scope,
            keeper: work.keeper,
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
        keeper: (s.keeper != of.keeper).then(|| s.keeper.clone()),
    }
}

/// What a save came to.
enum Outcome {
    Saved(Saved),
    Failed(WriteError),
    /// The write got no answer and the read after it got none either.
    Maybe,
}

/// The write, and after one that got no answer a read of the channel to tell whether it arrived.
fn send(
    fetch: &dyn Fetch,
    passkey: &dyn crate::platform::Passkey,
    origin: &str,
    slug: &str,
    change: &Change,
) -> Outcome {
    match works::edit(fetch, passkey, origin, slug, change) {
        Ok(saved) => Outcome::Saved(saved),
        Err(WriteError::NoAnswer) => match nav::get(fetch, origin) {
            Ok(nav) => match nav.works.iter().find(|w| w.slug == slug) {
                Some(w) if change.is_in(w) => Outcome::Saved(Saved::default()),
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
    /// The channel's or role's page the sheet closes to, if it closes to one.
    page: Option<u64>,
}

/// The channel's or role's page under the sheet `id`, alone or with threads and the like beside it.
fn page_under(st: &State, id: u64) -> Option<u64> {
    let under = st.nav.entries().iter().rev().skip_while(|i| **i != id);
    let page = under.skip(1).find(|i| !rail(st.screen(**i)))?;
    matches!(st.screen(*page), Screen::Channel(_)).then_some(*page)
}

/// Save: New channel's own checks of the fields that changed, then the write.
pub(super) fn save(st: &mut State) {
    let id = *st.nav.top();
    let page = page_under(st, id);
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
    dispatch(st, id, Arc::new(Sent { slug, change, page }), false);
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
    let passkey = st.passkey.clone();
    let held = Arc::clone(&sent);
    let started = crate::ui::run(
        st,
        move |f| send(f, &*passkey, &origin, &held.slug, &held.change),
        move |st, outcome, tx| {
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
                outcome => landed(st, id, &sent, outcome, tx),
            }
        },
    );
    if !started {
        no_answer(st);
    }
}

/// A saved change closes the sheet and shows on the channel's page, in the sidebar and at the
/// top; where tickets stay in the channel, the line of the page the sheet closes to says so, and
/// nothing does where that page has no such line (D-1563-1).
fn landed(st: &mut State, id: u64, sent: &Sent, outcome: Outcome, tx: &mut Tx) {
    let line = match outcome {
        Outcome::Saved(saved) => {
            let Sent { slug, change, page } = sent;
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
                    of.keeper = change.keeper.clone().unwrap_or_else(|| of.keeper.clone());
                }
            }
            // A thread drawn over the page is what the sheet closed to, not the page.
            let page = page.filter(|_| saved.staying > 0 && !crate::ui::rail_covers(st));
            if page.is_some_and(|page| channel::quiet(st, page, &saved.text)) {
                tx.announce(saved.text, LiveRegion::Polite);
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
