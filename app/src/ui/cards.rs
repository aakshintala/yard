//! The cards a thread draws under a post, as the page does (app.md, ticket 7): a question's card
//! (console-api.md, Amendment 20) and a role's form card (console-cards.md, version 1). Each
//! answers from its own controls; a card the app cannot
//! draw shows its text form, and the reply box answers it.
//! Here: what the owner has done to a card and not sent, and sending its answer. Edit it when
//! what a card keeps or when it sends changes; a form's values are `cards/form.rs`, and how a
//! card looks is `cards/draw.rs`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{El, TextEdit, Tx};
use rune_kit::Kit;
use serde::{Deserialize, Serialize};

use super::thread::{find, find_uid, refresh};
use super::{Screen, State};
use crate::client::picture::WriteError;
use crate::client::thread::{self as client, FormCard, Post, Question, QuestionOption};

mod draw;
mod form;
pub(crate) use draw::question;
#[cfg(test)]
use form::is_date;
use form::{Form, date_field, edits, flip, moment_field, note_edits, number, set_value, value_of};

/// What the owner has done to a thread's cards and not sent.
#[derive(Default)]
pub(crate) struct Cards {
    /// The option picked on the question the owner owes: its card offers Send answer.
    pub(crate) pick: Option<(u64, String)>,
    /// Answered questions unfolded with Show.
    unfolded: HashSet<u64>,
    /// Each live form card's controls, from its starting values.
    forms: HashMap<u64, Form>,
    /// A submitted form kept as a draft across an update and an app restart.
    saved_forms: HashMap<u64, serde_json::Map<String, serde_json::Value>>,
    /// Each question card's own note, opened with its Add a note, by post: the note its Send
    /// answer sends with the option (t-1166), and the one "Close with note" sends alone.
    notes: HashMap<u64, TextEdit>,
    /// The form cards whose note field is open in place of their buttons. Never kept: a screen
    /// opens it again from a kept note that is not blank (D-1576-1).
    noting: HashSet<u64>,
    /// Cards whose close was refused, whose lost close was not found, or whose note changed
    /// after a write began: each keeps its note while this screen is open.
    held: HashSet<u64>,
    /// An answer of a card is out.
    pub(crate) sending: bool,
    /// Why a card's answer was not taken, by its post.
    errors: HashMap<u64, String>,
    /// Cards whose answer or close got no reply: the console may have it, and the next read says.
    /// Each holds what was sent besides an option, to clear from the reply box once the read
    /// shows it was taken.
    unsure: HashMap<u64, Submitted>,
}

/// What an option answer sent besides the option: the card's note as typed (trimmed on the
/// wire), and the files uploaded for it from the reply box. `draft` is the reply box's draft to clear once the answer is shown
/// taken; an answer no longer sends the draft (t-1166), so it is empty, but a copy kept by an
/// older build may hold one.
#[derive(Default, Clone, Serialize, Deserialize)]
pub(crate) struct Submitted {
    pub(crate) draft: String,
    pub(crate) note: String,
    pub(crate) files: Vec<u64>,
    /// The device's clock when it was sent, in milliseconds.
    pub(crate) at: i64,
    /// A close with only a note, not an option answer.
    #[serde(default)]
    pub(crate) close: bool,
}

impl Submitted {
    /// Whether `p`, the post that answered the question, is the answer that was sent.
    fn made(&self, p: &Post) -> bool {
        let mut files: Vec<u64> = p.files.iter().map(|f| f.id).collect();
        let mut mine = self.files.clone();
        files.sort_unstable();
        mine.sort_unstable();
        p.sender == "owner" && p.at >= self.at && p.text.contains(self.note.trim()) && files == mine
    }

    /// Whether `p` is the post a close with this note wrote: the owner's, saying just the note.
    fn closed(&self, p: &Post) -> bool {
        p.text.trim() == self.note.trim() && self.made(p)
    }

    fn carries(&self) -> bool {
        !self.draft.is_empty() || !self.files.is_empty()
    }
}

impl Cards {
    /// Starts the controls of each form card that waits for an answer and has none yet.
    pub(crate) fn start(&mut self, thread: &client::Thread) {
        for p in &thread.posts {
            if p.answered.is_none()
                && !self.forms.contains_key(&p.id)
                && let Some(card) = p.form().and_then(FormCard::of)
            {
                let values = self.saved_forms.get(&p.id).unwrap_or(&card.values);
                self.forms.insert(p.id, Form::start(&card, values));
            }
        }
    }
}

impl Cards {
    /// The answers that got no reply, to keep with the app's settings: leaving the thread or the
    /// app must not forget what they sent before a read says whether they were taken.
    pub(crate) fn unsure_answers(&self) -> Vec<(u64, Submitted)> {
        self.unsure.iter().map(|(p, s)| (*p, s.clone())).collect()
    }

    /// The question cards' open notes, to keep with the app's settings: leaving the thread or
    /// the app must not lose a note not yet sent (t-1166).
    pub(crate) fn kept_notes(&self) -> Vec<(u64, String)> {
        let mut out: Vec<(u64, String)> = self
            .notes
            .iter()
            .map(|(p, e)| (*p, e.text.clone()))
            .collect();
        out.sort_unstable();
        out
    }

    /// The note `post`'s card sends with its option: empty when none is written.
    pub(crate) fn note(&self, post: u64) -> String {
        self.notes
            .get(&post)
            .map(|e| e.text.trim().to_owned())
            .unwrap_or_default()
    }

    /// Cards with the answers that got no reply, and the notes open, when the thread was last
    /// open.
    pub(crate) fn restored(
        unsure: Vec<(u64, Submitted)>,
        notes: Vec<(u64, String)>,
        saved_forms: HashMap<u64, serde_json::Map<String, serde_json::Value>>,
    ) -> Self {
        Cards {
            saved_forms,
            unsure: unsure.into_iter().collect(),
            noting: notes
                .iter()
                .filter(|(_, n)| !n.trim().is_empty())
                .map(|(p, _)| *p)
                .collect(),
            notes: notes
                .into_iter()
                .map(|(p, n)| (p, TextEdit::new(n)))
                .collect(),
            ..Cards::default()
        }
    }

    /// An answer to `post` is about to go: what an earlier one left under it is stale.
    pub(crate) fn begin(&mut self, post: u64) {
        self.errors.remove(&post);
        self.unsure.remove(&post);
        self.held.remove(&post);
    }

    /// A read landed: what the thread now says settles what the owner had open. A card that is
    /// no longer waiting for the owner (answered here or by another client, expired, or its
    /// thread closed) loses its pick, its note and its error, unless the note changed after a
    /// write began, its close was refused, or its lost close is not in the thread. An answer that
    /// got no reply is known not to have been taken when its card still waits. Gives what those
    /// the read shows taken had sent besides an option: the reply box is done with it.
    pub(crate) fn settle(
        &mut self,
        thread: &client::Thread,
        writing: &HashMap<u64, String>,
    ) -> Vec<Submitted> {
        let waits = |post: u64| {
            thread.state == "open"
                && thread
                    .posts
                    .iter()
                    .any(|p| p.id == post && p.answered.is_none())
        };
        if self.pick.as_ref().is_some_and(|(post, _)| !waits(*post)) {
            self.pick = None;
        }
        for (post, sent) in writing {
            if !waits(*post) && self.notes.get(post).is_some_and(|note| note.text != *sent) {
                self.held.insert(*post);
            }
        }
        let mut taken = Vec::new();
        for (post, sent) in std::mem::take(&mut self.unsure) {
            if self
                .notes
                .get(&post)
                .is_some_and(|note| note.text != sent.note)
            {
                self.held.insert(post);
            }
            // A close is in the thread as the owner's post, wherever the question stands now.
            if sent.close && !thread.posts.iter().any(|p| sent.closed(p)) {
                self.held.insert(post);
                self.errors.insert(post, "This may not have sent.".into());
                continue;
            }
            if waits(post) {
                if !sent.close {
                    self.errors.insert(post, WriteError::NoAnswer.line());
                }
                continue;
            }
            let made = sent.close
                || thread
                    .posts
                    .iter()
                    .find(|p| p.id == post)
                    .and_then(|p| p.answered)
                    .and_then(|a| thread.posts.iter().find(|p| p.id == a))
                    .is_some_and(|a| sent.made(a));
            if sent.carries() && made {
                taken.push(sent);
            }
        }
        let held = &self.held;
        self.errors
            .retain(|post, _| waits(*post) || held.contains(post));
        self.notes
            .retain(|post, _| waits(*post) || held.contains(post));
        taken
    }
}

/// The cards of thread `id`, in its open screen.
fn cards(st: &mut State, id: u64) -> Option<&mut Cards> {
    find(st, id).map(|t| &mut t.cards)
}

/// Add a note on question card `post` of thread `id`, or a form card's Close with a note: opens
/// the card's note, kept from then on, and puts the cursor in it (on iPhone the keyboard comes up
/// with it).
fn open_note(st: &mut State, tx: &mut Tx, id: u64, post: u64) {
    if let Some(c) = cards(st, id) {
        c.notes.entry(post).or_default();
        c.noting.insert(post);
    }
    super::thread::keep_notes(st, id);
    tx.focus(format!("note-{post}"), true);
}

/// A form card's Cancel: its buttons come back, and the note is kept.
fn cancel_note(st: &mut State, id: u64, post: u64) {
    if let Some(c) = cards(st, id) {
        c.noting.remove(&post);
    }
}

/// A card write was taken: forget its note only when it is still the note sent.
pub(crate) fn closed(st: &mut State, id: u64, post: u64, sent: &str) {
    if let Some(c) = cards(st, id) {
        if c.notes.get(&post).is_some_and(|note| note.text == sent) {
            c.notes.remove(&post);
            c.noting.remove(&post);
        } else if c.notes.contains_key(&post) {
            // A later read of the settled card must not discard the newer note either.
            c.held.insert(post);
        }
    }
    super::thread::keep_notes(st, id);
}

/// `yardd` refused the close of question `post` of thread `id`: the card says why, keeps its
/// note, and the thread is read again.
pub(crate) fn close_refused(st: &mut State, id: u64, post: u64, line: String) {
    if let Some(c) = cards(st, id) {
        c.held.insert(post);
        c.errors.insert(post, line);
    }
    refresh(st, id);
}

/// The open calendar of a form card's date picker, over the window: the card draws the field in
/// its thread, and Rune anchors the calendar to it by its key.
pub(super) fn layer(st: &State, k: &Kit, layer: &mut Vec<El>) {
    let open = st
        .conversation_screens()
        .filter(|(i, _)| st.nav.entries().contains(i))
        .filter_map(|(_, s)| match s {
            Screen::Thread(t) if !t.cards.sending => Some(t),
            _ => None,
        });
    for t in open {
        for (post, form) in &t.cards.forms {
            for (key, d) in form.dates.iter().filter(|(_, d)| d.is_picker_open()) {
                let label = form.labels.get(key).map_or(key.as_str(), String::as_str);
                drop(date_field(d, label, true, t.id, *post, key).build(k, layer));
            }
            for (key, d) in form.moments.iter().filter(|(_, d)| d.is_picker_open()) {
                let label = form.labels.get(key).map_or(key.as_str(), String::as_str);
                drop(moment_field(d, label, true, t.id, *post, key).build_with_picker(k, layer));
            }
        }
    }
}

/// What a card's answer writes, and what it does to the card once the console has it. Each
/// runs again, unchanged, when the owner signs in after a 401 `sign_in`.
type Work = Arc<dyn Fn(&dyn crate::client::Fetch) -> Result<(), WriteError> + Send + Sync>;
type Done = Arc<dyn Fn(&mut State, &mut Tx) + Send + Sync>;

/// Sends what `work` writes for a card of thread `id`, and reads the thread again once it is
/// taken. `done` runs on the answer before that, with the thread's cards. A 401 `sign_in` opens
/// the sign-in sheet, and once the owner has signed in the same write goes once more
/// (app.md, Sign-in).
fn answer(st: &mut State, id: u64, post: u64, work: Work, done: Done) {
    answer_as(st, id, post, work, done, false);
}

/// [`answer`]; `again` when it is the one sent by itself after sign-in, which is not sent a
/// third time.
fn answer_as(st: &mut State, id: u64, post: u64, work: Work, done: Done, again: bool) {
    let Some(t) = find(st, id) else { return };
    let origin = t.origin.clone();
    if st
        .card_writes
        .keys()
        .any(|(o, thread, _)| o == &origin && *thread == id)
    {
        return;
    }
    let Some(t) = find(st, id) else { return };
    if t.cards.sending {
        return;
    }
    t.cards.sending = true;
    t.cards.begin(post);
    let uid = t.uid();
    let form_key = forms_key(&t.origin, id);
    let pending = (origin.clone(), id, post);
    st.card_writes.insert(pending.clone(), String::new());
    let cleanup = pending.clone();
    let (sent, kept, then) = (Arc::clone(&work), Arc::clone(&work), Arc::clone(&done));
    let started = super::run(
        st,
        move |fetch| sent(fetch),
        move |st, answer, tx| {
            st.card_writes.remove(&pending);
            if answer.is_ok() {
                let mut saved = crate::prefs::get::<
                    HashMap<u64, serde_json::Map<String, serde_json::Value>>,
                >(&st.prefs, &form_key)
                .unwrap_or_default();
                saved.remove(&post);
                if saved.is_empty() {
                    st.unset(&form_key);
                } else {
                    st.put(&form_key, &saved);
                }
            }
            let Some(t) = find(st, id).filter(|t| t.origin == origin) else {
                return;
            };
            t.cards.sending = false;
            t.sending = false;
            match answer {
                Ok(()) => {
                    t.cards.saved_forms.remove(&post);
                    done(st, tx);
                    refresh(st, id);
                }
                Err(WriteError::NoAnswer) => unsure(st, id, post, Submitted::default()),
                Err(WriteError::SignIn) if !again => {
                    let retry: super::signin::Again = Box::new(move |st, signed| {
                        if signed {
                            answer_as(st, id, post, kept, then, true);
                        } else if let Some(t) = find_uid(st, id, uid) {
                            t.cards.errors.insert(post, WriteError::SignIn.line());
                        }
                    });
                    super::signin::refused(st, retry);
                }
                Err(e) => drop(t.cards.errors.insert(post, e.line())),
            }
        },
    );
    if !started {
        st.card_writes.remove(&cleanup);
        if let Some(c) = cards(st, id) {
            c.sending = false;
            c.errors.insert(post, WriteError::NoAnswer.line());
        }
    }
}

/// An answer to `post` of thread `id` got no reply: the console may have taken it, so the card
/// says it is checking and the thread is read again; that read settles the line, and clears
/// from the reply box what `sent` carried when it shows the answer was taken.
pub(crate) fn unsure(st: &mut State, id: u64, post: u64, sent: Submitted) {
    if let Some(c) = cards(st, id) {
        c.sending = false;
        c.unsure.insert(post, sent);
        c.errors.insert(
            post,
            "Yard did not answer. Checking whether it took this".into(),
        );
    }
    super::thread::keep_unsure_answers(st, id);
    refresh(st, id);
}

/// An answer to `post` of thread `id` was refused: the card says why.
pub(crate) fn refused(st: &mut State, id: u64, post: u64, line: String) {
    if let Some(c) = cards(st, id) {
        c.errors.insert(post, line);
    }
}

/// Submitted form values stay beside the thread's other drafts until accepted.
pub(super) fn forms_key(origin: &str, id: u64) -> String {
    format!("card-forms:thread:{origin}:{id}")
}

fn press_button(st: &mut State, id: u64, post: u64, source: String) {
    let Some(t) = find(st, id) else { return };
    let origin = t.origin.clone();
    if st
        .card_writes
        .keys()
        .any(|(o, thread, _)| o == &origin && *thread == id)
    {
        return;
    }
    let Some(t) = find(st, id) else { return };
    let card = match &t.read {
        super::thread::Read::Ready(th) => th
            .posts
            .iter()
            .find(|p| p.id == post)
            .and_then(|p| p.form())
            .and_then(FormCard::of),
        _ => None,
    };
    let Some((card, form)) = card.zip(t.cards.forms.get(&post)) else {
        return;
    };
    let values = match form.read(&card) {
        Ok(v) => v,
        Err(line) => {
            // Rule errors are drawn from the current controls on every frame, so keeping a
            // second copy here would leave an obsolete error after the owner edits the field.
            if !card.fields.iter().any(|field| {
                form.visible(&card, field) && form.rule_error(field).as_deref() == Some(&line)
            }) {
                t.cards.errors.insert(post, line);
            }
            return;
        }
    };
    let origin = t.origin.clone();
    let key = forms_key(&origin, id);
    let mut saved = crate::prefs::get::<HashMap<u64, serde_json::Map<String, serde_json::Value>>>(
        &st.prefs, &key,
    )
    .unwrap_or_default();
    saved.insert(post, values.clone());
    st.put(&key, &saved);
    let passkey = Arc::clone(&st.passkey);
    let work: Work = Arc::new(move |fetch| {
        client::answer_card(fetch, &*passkey, &origin, post, &source, &values)
    });
    answer(
        st,
        id,
        post,
        work,
        Arc::new(move |st, _| {
            if let Some(c) = cards(st, id) {
                c.forms.remove(&post);
            }
        }),
    );
}

/// A question's answer: its post, the option it chose when its text starts "<key>." or
/// "<key>,", and what it says after that (and after the option's label on the "<key>." line),
/// which shows as a note. An answer in words matches no option (the page's `answerOf`), and on a
/// question with a form card none does: its options are arguments, and only its buttons answer.
pub(crate) struct Answer<'a> {
    pub(crate) post: &'a Post,
    pub(crate) opt: Option<&'a QuestionOption>,
    pub(crate) note: String,
}

pub(crate) fn answer_of<'a>(p: &Post, q: &'a Question, posts: &'a [Post]) -> Option<Answer<'a>> {
    let ans = posts.iter().find(|x| Some(x.id) == p.answered)?;
    let words = ans.text.trim_start();
    let choices = q.options.iter().filter(|_| p.form().is_none());
    let mut opts: Vec<&QuestionOption> = choices.collect();
    opts.sort_by_key(|o| std::cmp::Reverse(o.key.len()));
    for o in opts {
        let Some(after) = words
            .strip_prefix(o.key.as_str())
            .filter(|_| !o.key.is_empty())
        else {
            continue;
        };
        let after = after.trim_start();
        let (mark, rest) = match after.chars().next() {
            Some(m @ ('.' | ',')) => (m, after[1..].trim_start_matches([' ', '\t'])),
            _ => continue,
        };
        let first = rest.split('\n').next().unwrap_or("");
        let rest = if mark == '.' && first.trim() == o.label.trim() {
            &rest[first.len()..]
        } else {
            rest
        };
        return Some(Answer {
            post: ans,
            opt: Some(o),
            note: rest.trim().to_owned(),
        });
    }
    Some(Answer {
        post: ans,
        opt: None,
        note: String::new(),
    })
}

/// The answer posts the window does not draw: each matched an option of a question in the
/// window, and shows on its card. An answer whose question is above the window shows as a post.
pub(crate) fn folded(thread: &client::Thread, shown: &[Post]) -> HashSet<u64> {
    shown
        .iter()
        .filter_map(|p| answer_of(p, p.question.as_ref()?, &thread.posts))
        .filter(|a| a.opt.is_some())
        .map(|a| a.post.id)
        .collect()
}

/// Whether `p` is a question that waits on the owner: `thread` is open and owes the owner, and
/// the question is to the owner and unanswered. One closed with a note, dismissed or withdrawn
/// has no answer, but its thread is no longer open.
pub(crate) fn waits_on_owner(thread: &client::Thread, p: &Post) -> bool {
    thread.state == "open"
        && thread.owes.iter().any(|o| o == "owner")
        && p.question.is_some()
        && p.answered.is_none()
        && p.to.as_deref() == Some("owner")
        && p.sender != "owner"
}

/// The question the owner owes: the latest that [`waits_on_owner`].
pub(crate) fn owed(thread: &client::Thread) -> Option<u64> {
    thread
        .posts
        .iter()
        .rev()
        .find(|p| waits_on_owner(thread, p))
        .map(|p| p.id)
}

#[cfg(test)]
mod tests;
