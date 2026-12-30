//! Editing a post in its thread's reply box (docs/design/app.md, Editing a post): the edit that
//! sets the draft aside, what the device keeps of it, its Save with the revision it read, what
//! the server's answer leaves in the box, and the lines above the box while it edits.

use rune::{El, ScrollSpec, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit};
use serde::{Deserialize, Serialize};

use super::{Read, Thread, find, focus_reply, refresh};
use crate::client::edits::{self, Saved};
use crate::client::nav::Nav;
use crate::client::picture::WriteError;
use crate::client::thread::Post;
use crate::ui::{State, attach, links, mac_box, rich, signin};

/// What the app says when another post's edit, or a reply, would take the box from an edit.
const BUSY: &str = "Finish or cancel your edit first";

/// The most of the current text a changed post shows above the box, before it scrolls.
const CURRENT_MAX: f32 = 120.0;

/// An unfinished edit, as the device keeps it.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Kept {
    post: u64,
    /// The revision a Save replaces.
    at: u64,
    /// The post's text as it was read at `at`.
    original: String,
    /// What the box holds, as Markdown.
    text: String,
    /// The post has files, so a Save may leave its text blank.
    files: bool,
    /// What a Save sent, until something says whether it was taken.
    sent: Option<String>,
    problem: Option<Problem>,
}

/// Why the last Save left the edit open.
#[derive(Serialize, Deserialize, Clone, Debug)]
enum Problem {
    /// The post changed since it was opened; `original` is its text now.
    Stale,
    Refused(String),
}

/// The edit a thread's box holds.
pub(super) struct Editing {
    kept: Kept,
    /// The reply's draft, set aside.
    aside: TextEdit,
    /// `original` as the box writes it back: the text that is no change.
    was: String,
    saving: bool,
    /// The read that says whether a Save with no reply was taken.
    read: Option<u64>,
}

fn key(origin: &str, id: u64) -> String {
    format!("edit:thread:{origin}:{id}")
}

/// Where the post that the draft set aside answers is kept. The draft's text and files have keys
/// of their own; its quote is kept only while an edit holds the box.
fn quote_key(origin: &str, id: u64) -> String {
    format!("edit-quote:thread:{origin}:{id}")
}

/// Drops the quote kept with the draft set aside: the reply that carried it was taken.
pub(super) fn drop_quote(st: &mut State, origin: &str, id: u64) {
    st.unset(&quote_key(origin, id));
}

fn unchanged(original: &str, phone: bool) -> String {
    rich::to_markdown(&rich::restore(original, &[], phone))
        .trim()
        .to_owned()
}

/// Whether `text` starts with the word RATIFIED, a line no one edits.
pub(crate) fn ratified(text: &str) -> bool {
    text.split_whitespace().next() == Some("RATIFIED")
}

/// Whether Edit is offered on `p`: the owner's own post that the fields the app has do not show
/// to be protected. The server refuses any other.
pub(crate) fn editable(p: &Post) -> bool {
    p.sender == "owner"
        && !matches!(p.kind.as_str(), "decision" | "answer" | "event")
        && p.card.is_null()
        && p.card_answer.is_none()
        && !ratified(&p.text)
}

/// The reply's draft, which an edit sets aside.
pub(super) fn reply_draft(t: &mut Thread) -> &mut TextEdit {
    match &mut t.editing {
        Some(e) => &mut e.aside,
        None => &mut t.draft,
    }
}

/// Whether the box of the open thread `id` holds an edit.
pub(crate) fn active(st: &mut State, id: u64) -> bool {
    find(st, id).is_some_and(|t| t.editing.is_some())
}

/// Whether the box of thread `id` holds an edit, saying so when it does: what would change the
/// reply's draft waits for it.
pub(crate) fn blocked(st: &mut State, id: u64, tx: &mut Tx) -> bool {
    let editing = active(st, id);
    if editing {
        attach::notice(st, BUSY, tx);
    }
    editing
}

/// Takes the box for `kept`, setting the draft aside.
fn enter(t: &mut Thread, kept: Kept, edit: TextEdit, saving: bool, phone: bool) {
    let was = unchanged(&kept.original, phone);
    let aside = std::mem::replace(&mut t.draft, edit);
    t.before = t.draft.text.clone();
    t.mention = None;
    t.editing = Some(Editing {
        kept,
        aside,
        was,
        saving,
        read: None,
    });
}

/// Puts the edit kept for this thread back in its box, on a screen just opened, and the quote of
/// the draft it set aside back with that draft.
pub(super) fn restore(st: &mut State, t: &mut Thread) {
    t.quoting = crate::prefs::get(&st.prefs, &quote_key(&t.origin, t.id));
    let key = key(&t.origin, t.id);
    let Some(mut kept) = crate::prefs::get::<Kept>(&st.prefs, &key) else {
        // The edit ended with the thread closed, and this screen now holds its draft's quote.
        drop_quote(st, &t.origin, t.id);
        return;
    };
    let phone = st.device.phone;
    let edit = mac_box::restore(st, &key, &kept.text, phone);
    kept.text = rich::to_markdown(&edit);
    let saving = st.saving.contains(&(t.origin.clone(), t.id));
    enter(t, kept, edit, saving, phone);
}

/// Edit on post `post` of the open thread `id`.
pub(in crate::ui) fn begin(st: &mut State, id: u64, post: u64, tx: &mut Tx) {
    let phone = st.device.phone;
    let Some(t) = find(st, id) else { return };
    if let Some(editing) = &t.editing {
        if editing.kept.post != post {
            attach::notice(st, BUSY, tx);
        }
        focus_reply(st, tx);
        return;
    }
    let Read::Ready(thread) = &t.read else { return };
    let Some(p) = thread.posts.iter().find(|p| p.id == post) else {
        return;
    };
    if !editable(p) {
        attach::notice(st, "This post can't be edited", tx);
        return;
    }
    let edit = rich::restore(&p.text, &[], phone);
    let kept = Kept {
        post,
        at: p.revision,
        original: p.text.clone(),
        text: rich::to_markdown(&edit),
        files: !p.files.is_empty(),
        sent: None,
        problem: None,
    };
    enter(t, kept, edit, false, phone);
    let quote = t.quoting.map(|quote| (quote_key(&t.origin, id), quote));
    if let Some((key, quote)) = quote {
        st.put(&key, &quote);
    }
    keep(st, id);
    focus_reply(st, tx);
}

/// Keeps what the box holds as the edit's text.
pub(super) fn keep(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else { return };
    let Some(e) = &mut t.editing else { return };
    e.kept.text = rich::to_markdown(&t.draft);
    let kept = e.kept.clone();
    let key = key(&t.origin, id);
    let pills = rich::pills(&t.draft);
    mac_box::keep_pills(st, &key, &kept.text, pills);
    st.put(&key, &kept);
}

/// The open screens of thread `id` of `origin`.
fn screens<'a>(
    st: &'a mut State,
    origin: &'a str,
    id: u64,
) -> impl Iterator<Item = &'a mut Thread> + 'a {
    st.conversation_screens_mut()
        .filter_map(move |(_, s)| match s {
            crate::ui::Screen::Thread(t) if t.id == id && t.origin == origin => Some(t),
            _ => None,
        })
}

/// Ends the edit: the draft goes back in the box, and nothing of the edit is kept. With the
/// thread closed, the draft's quote stays kept for the screen that opens next.
fn leave(st: &mut State, origin: &str, id: u64) {
    if find(st, id).is_some_and(|t| t.origin == origin) {
        drop_quote(st, origin, id);
    }
    for t in screens(st, origin, id) {
        if let Some(e) = t.editing.take() {
            t.draft = e.aside;
            t.before = t.draft.text.clone();
            t.mention = None;
        }
    }
    let key = key(origin, id);
    st.unset(&key);
    mac_box::keep_pills(st, &key, "", Vec::new());
}

/// Cancel, which waits while a Save is out.
pub(super) fn cancel(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else { return };
    if t.editing.as_ref().is_some_and(|e| !e.saving) {
        let origin = t.origin.clone();
        leave(st, &origin, id);
    }
}

/// Escape in the box: Cancel, when it holds an edit.
pub(in crate::ui) fn escape(st: &mut State, id: u64) -> bool {
    let editing = active(st, id);
    if editing {
        cancel(st, id);
    }
    editing
}

/// Whether Save can be pressed: a changed text, not blank unless the post has files, and no Save
/// out or waiting to be read back.
pub(super) fn ready(t: &Thread) -> bool {
    let Some(e) = &t.editing else { return false };
    let words = rich::to_markdown(&t.draft);
    let words = words.trim();
    !e.saving && e.kept.sent.is_none() && words != e.was && (!words.is_empty() || e.kept.files)
}

/// Keeps `kept` and shows it in the thread's boxes, with no Save out.
fn apply(st: &mut State, origin: &str, id: u64, kept: Kept) {
    let phone = st.device.phone;
    for t in screens(st, origin, id) {
        if let Some(e) = &mut t.editing {
            e.was = unchanged(&kept.original, phone);
            e.kept = kept.clone();
            e.saving = false;
        }
    }
    st.put(&key(origin, id), &kept);
}

/// The server holds `sent` at `revision`. The edit is over, unless more was typed since, which
/// stays as an edit of the new revision.
fn done(st: &mut State, origin: &str, id: u64, mut kept: Kept, sent: String, revision: u64) {
    // An iPhone box holds a display name as typed, and the post has the id for it (D-1448-1).
    let typed = kept.text.trim();
    let nav = crate::ui::home::nav_now(st);
    let names = nav.map(Nav::display_names).unwrap_or_default();
    if typed == sent || links::mentions_to_ids(typed, &super::roles(nav), &names) == sent {
        leave(st, origin, id);
    } else {
        kept.at = revision;
        kept.original = sent;
        kept.sent = None;
        kept.problem = None;
        apply(st, origin, id, kept);
    }
}

/// Save: writes the box's text in place of the post's, at the revision the edit read. `again`
/// when it is the one sent by itself after sign-in, which is not sent a third time.
pub(super) fn save(st: &mut State, id: u64, again: bool) {
    let Some(t) = find(st, id) else { return };
    if !ready(t) {
        return;
    }
    let words = super::sendable(t.nav.as_ref(), &t.draft).trim().to_owned();
    let origin = t.origin.clone();
    let Some(e) = &mut t.editing else { return };
    e.saving = true;
    e.kept.sent = Some(words.clone());
    e.kept.problem = None;
    let (post, at, kept) = (e.kept.post, e.kept.at, e.kept.clone());
    st.put(&key(&origin, id), &kept);
    st.saving.insert((origin.clone(), id));
    let (to, body) = (origin.clone(), words.clone());
    let started = crate::ui::run(
        st,
        move |fetch| edits::save(fetch, &to, post, at, &body),
        move |st, answer, _| saved(st, &origin, id, &words, answer, again),
    );
    if !started {
        let Some(t) = find(st, id) else { return };
        let origin = t.origin.clone();
        st.saving.remove(&(origin.clone(), id));
        let mut kept = kept;
        kept.sent = None;
        kept.problem = Some(Problem::Refused("Not saved: Yard did not answer".into()));
        apply(st, &origin, id, kept);
    }
}

/// The answer to a Save of `sent`, whichever screen of the thread is open, or none.
fn saved(
    st: &mut State,
    origin: &str,
    id: u64,
    sent: &str,
    answer: Result<Saved, WriteError>,
    again: bool,
) {
    st.saving.remove(&(origin.to_owned(), id));
    let Some(mut kept) = crate::prefs::get::<Kept>(&st.prefs, &key(origin, id)) else {
        return;
    };
    if kept.sent.as_deref() != Some(sent) {
        return;
    }
    match answer {
        Ok(Saved::Done(revision)) => done(st, origin, id, kept, sent.to_owned(), revision),
        Ok(Saved::Stale { revision, text }) => {
            kept.at = revision;
            kept.original = text;
            kept.sent = None;
            kept.problem = Some(Problem::Stale);
            apply(st, origin, id, kept);
        }
        // The read says whether it was taken, so `sent` stays.
        Err(WriteError::NoAnswer) => apply(st, origin, id, kept),
        Err(e) => {
            let signin = matches!(e, WriteError::SignIn) && !again;
            kept.sent = None;
            kept.problem = (!signin).then(|| Problem::Refused(refusal(e)));
            apply(st, origin, id, kept);
            if signin {
                let then: signin::Again = Box::new(move |st, signed| {
                    if signed {
                        save(st, id, true);
                    } else if let Some(t) = find(st, id)
                        && let Some(e) = &mut t.editing
                    {
                        e.kept.problem = Some(Problem::Refused(refusal(WriteError::SignIn)));
                        keep(st, id);
                    }
                });
                signin::refused(st, then);
                return;
            }
        }
    }
    if find(st, id).is_some_and(|t| t.origin == origin) {
        refresh(st, id);
    }
}

fn refusal(e: WriteError) -> String {
    match e {
        WriteError::NoAnswer => "Not saved: Yard did not answer".into(),
        WriteError::SignIn => "Not saved: sign in to Yard first".into(),
        WriteError::Refused(why) => format!("Not saved: {why}"),
    }
}

/// A read of thread `t`, numbered `seq`, is going out: it answers a Save that got no reply.
pub(super) fn reading(t: &mut Thread) {
    let seq = t.seq;
    if let Some(e) = &mut t.editing
        && e.kept.sent.is_some()
        && !e.saving
    {
        e.read = Some(seq);
    }
}

/// What the read `seq` of thread `id`, now on the screen, says of a Save that got no reply.
pub(super) fn read_back(st: &mut State, id: u64, seq: u64) {
    let Some(t) = find(st, id) else { return };
    let (Some(e), Read::Ready(thread)) = (&mut t.editing, &t.read) else {
        return;
    };
    if e.read != Some(seq) {
        return;
    }
    let Some(p) = thread.posts.iter().find(|p| p.id == e.kept.post) else {
        return;
    };
    e.read = None;
    let mut kept = e.kept.clone();
    let Some(sent) = kept.sent.take() else { return };
    let origin = t.origin.clone();
    if p.text.trim() == sent {
        let revision = p.revision;
        done(st, &origin, id, kept, sent, revision);
        return;
    }
    if p.revision == kept.at {
        kept.problem = Some(Problem::Refused(refusal(WriteError::NoAnswer)));
    } else {
        kept.at = p.revision;
        kept.original = p.text.clone();
        kept.problem = Some(Problem::Stale);
    }
    apply(st, &origin, id, kept);
}

/// The lines above the box while it edits: what it is doing, with Cancel, and what the last Save
/// left. Empty when it does not edit.
pub(super) fn head(t: &Thread, k: &Kit) -> Vec<El> {
    let Some(e) = &t.editing else {
        return Vec::new();
    };
    let id = t.id;
    let line = row()
        .key("editing")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text("Editing your post")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .grow(1.0)
                .min_w(0.0)
                .wrap(),
        )
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .disabled(e.saving)
                .on_press(move |st: &mut State| cancel(st, id))
                .build(k)
                .key("editing-cancel"),
        );
    let mut out = vec![line];
    let said = |key: &str, words: &str, color| {
        text(words.to_owned())
            .key(key.to_owned())
            .w_full()
            .font(k.ty.small)
            .color(color)
            .wrap()
    };
    match &e.kept.problem {
        Some(Problem::Stale) => {
            out.push(said(
                "edit-problem",
                "This post changed since you opened it",
                k.c.danger.fg,
            ));
            out.push(
                col()
                    .key("edit-current")
                    .w_full()
                    .max_h(CURRENT_MAX)
                    .scroll(ScrollSpec::default())
                    .child(said("edit-current-text", &e.kept.original, k.c.text_muted)),
            );
        }
        Some(Problem::Refused(why)) => out.push(said("edit-problem", why, k.c.danger.fg)),
        None => {}
    }
    if e.kept.sent.is_some() && !e.saving {
        out.push(said(
            "edit-waiting",
            "Checking whether the edit was saved",
            k.c.text_muted,
        ));
    }
    out
}
