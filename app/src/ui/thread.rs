//! A thread (app.md, ticket 6): a one-row header, "Thread" and its place with no title (D-734-1),
//! then one scroll opening with what the thread is about and the members, and every post in one
//! layout (console-api.md, Amendments 2026-12-05 (2) and (7), and 2026-12-07 (16)); the reply
//! box under it. On the Mac it opens in the rail.
//!
//! The whole thread is read with `GET /api/topics/{id}` and shown in windows (D-299-1): the
//! newest [`WINDOW`] posts, and the next [`WINDOW`] above each time the top is reached.
//!
//! Opened from search (app.md, ticket 20) it is read with the words, opens at the first post
//! that holds them, marks them, and shows the find bar above the reply box.
//!
//! Sending, reading, seen markers, picks and drawing live in their named modules; state and opening stay here.
//! A stand-up's thread is laid out, and opens, by `standup`.

use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use rune::{ScrollPos, TextEdit, Tx};
use serde::Serialize;

pub(super) mod bar;
pub(in crate::ui) mod comments;
pub(super) mod edit;
mod finder;
pub(super) mod history;
pub(super) mod keep;
pub(super) mod mention;
pub(super) mod menu;
pub(in crate::ui) mod pages;
mod post_link;
pub(crate) mod rail;
mod send;
mod standup;
pub(super) mod subscribers;
pub(crate) mod tick;
mod unsure;
mod view;

pub(in crate::ui) use view::conversation;
pub(crate) use view::view;
pub(super) use view::{at, tick_mark};
use view::{cut, posts};

pub(super) use post_link::fade;
pub(crate) use post_link::open_at;
#[cfg(any(target_os = "ios", test))]
pub(super) use seen::drawn as speed_drawn;
pub(super) use seen::measure_position;
#[cfg(any(target_os = "macos", test))]
pub(super) use seen::measure_reveal_all;
pub(super) use send::{busy, files, taken};
pub(crate) use send::{send, send_answer, send_close};

pub(crate) use finder::Find;
pub(super) use finder::open as find_in;
use unsure::{Check, Unsure, draft_key, notes_key, unsure_key};

use super::attach::{self, Attached, Target};
use super::conversation::hm;
use super::model_pick::{self, Group, Picked};
use super::{
    Device, Screen, State, about, cards, conversation, home, image, links, mac_box, post_actions,
    rich,
};
use crate::client::nav::Nav;
use crate::client::picture::WriteError;
use crate::client::thread::{self as client, Post};

/// Posts shown at once, and revealed per reach of the top (D-299-1).
pub(crate) const WINDOW: usize = 100;
/// A body longer than this shows its first part and "Show more" (Amendment (2)).
const LONG: usize = 2000;
/// How far above the bottom the view must stand to count as reading back.
const AWAY: f32 = 80.0;
/// Seconds between reads of a thread that is open (console-api.md, Refresh).
pub(crate) const EVERY: f64 = 5.0;

pub(crate) struct Thread {
    comment: Option<comments::Comment>,
    pub(crate) origin: String,
    pub(crate) id: u64,
    /// Tells this screen from another of the same thread, opened before or after it: an answer
    /// to a request of another one changes nothing.
    uid: u64,
    /// The title the row that opened it gave, until the read lands.
    pub(super) title: String,
    pub(crate) read: Read,
    /// The machines its foot offers (`placement.rs`).
    pub(super) choices: super::placement::Choices,
    /// The marks, pictures and roles of `@`: Home's nav when the thread opened, and each nav
    /// Home reads after ([`nav_landed`]), so a thread opened before Home's nav landed still gets
    /// one (t-1155).
    nav: Option<Nav>,
    /// The console's role names, read while `nav` is none, for the `@` list (t-1155).
    roster: Vec<String>,
    /// The oldest post in the window: it runs from here to the newest, or to `last`. Kept
    /// across refreshes.
    first: Option<u64>,
    /// The newest post in the window when it stops short of the newest: a thread opened at an
    /// old match holds [`WINDOW`] posts from it, so it never draws every post since. "Newer
    /// posts" and "Newest" go on.
    last: Option<u64>,
    pub(crate) draft: TextEdit,
    /// The draft's text as the last change left it, which typed Markdown is read against.
    before: String,
    /// The files attached to the draft.
    pub(crate) files: Vec<Attached>,
    pub(crate) sending: bool,
    /// Why the last reply, or Move (`bar/moving.rs`), was not done.
    error: Option<String>,
    /// The picks being written, which the box shows until each write answers.
    pending: Picked,
    /// A reply that got no answer, until a read says whether it went through.
    unsure: Option<Unsure>,
    /// Bumped by each read of this thread; an older answer changes nothing.
    seq: u64,
    pub(crate) reading: bool,
    /// Another screen has been drawn over it since it was last on top: it reads nothing while
    /// covered, and reads once when it is on top again ([`uncover`]).
    covered: bool,
    /// The newest post `yardd` has been told the owner has seen, and the one being told now.
    marked: u64,
    marking: Option<u64>,
    /// The `mark` of the read this screen opened the thread with: its first tell sends it, which
    /// clears an unread mark made before, and Mark read is offered only for a later one.
    opening_mark: u64,
    /// Mark unread was pressed on this screen, which is being left: it tells no read.
    pub(super) left: bool,
    /// Where the posts' viewport was last laid out, and the content it was laid out with.
    pub(super) scroll: Rc<Cell<(ScrollPos, u64)>>,
    pull_armed: bool,
    pull_busy: bool,
    /// Whether reaching the top may reveal more: not again until the view has left the top,
    /// since the frame after a reveal still reports the old place.
    armed: bool,
    /// Whether the owner has scrolled up from the newest post.
    away: bool,
    /// The newest post seen at the foot: a newer one while away shows "New messages".
    seen: u64,
    /// The tops of the posts' view and of the posts in it, as last laid out, in window points.
    top: f32,
    start: f32,
    /// The blank over a short thread's posts, held once a post is opened (`toggle`).
    blank: Option<f32>,
    /// Long posts opened with "Show more".
    more: HashSet<u64>,
    /// In a stand-up, "What the roles wrote" is open.
    roles_open: bool,
    /// Cards whose detail is open.
    detail: HashSet<u64>,
    /// Ticks whose words a long press has opened.
    ticks: HashSet<u64>,
    /// Its rail's panel is dropped under the bar (`rail.rs`).
    rail_open: bool,
    /// The list of its subscribers is dropped under the bar (`subscribers.rs`).
    subscribers_open: bool,
    /// The keyboard is on the bar's subscribers.
    subscribers_focused: bool,
    /// The find bar's words, while it is open.
    find: Option<Find>,
    /// The post the reply in the box quotes (Command-R): the reply carries it as `reply_to`.
    pub(super) quoting: Option<u64>,
    /// The post being edited in the box, while the reply's draft is set aside (`edit.rs`).
    editing: Option<edit::Editing>,
    /// The post Edit was chosen on before this thread was read, edited when the read lands.
    edit_next: Option<u64>,
    /// The role list the Mac reply's `@` has open (`mention.rs`).
    mention: Option<mention::Mention>,
    /// The `@` names picked or typed in the iPhone's reply box: its pills, which it has as
    /// plain text. Those still in a reply are its tags.
    picked: mention::Picks,
    /// The post a `#<n>` opened the thread at, until a read holding it lands, and the one
    /// marked, with the time its mark goes (app.md, Links in a post).
    goto: Option<u64>,
    /// The post it was last opened at, kept once shown: Next that needs you goes on from the
    /// question it is.
    pub(super) asked: Option<u64>,
    lit: Option<(u64, f64)>,
    /// What the owner has done to the thread's question and form cards.
    pub(super) cards: super::cards::Cards,
    /// The controls on `yardd`'s cards to the owner: a write out, and what the last came to.
    pub(super) owner: super::owner_cards::Owner,
}

pub(crate) enum Read {
    Loading,
    Ready(Box<client::Thread>),
    Failed,
}

impl Thread {
    pub(super) fn uid(&self) -> u64 {
        self.uid
    }

    /// The box holds an edit of a post.
    pub(super) fn editing(&self) -> bool {
        self.editing.is_some()
    }

    /// Why the last reply was not sent.
    #[cfg(test)]
    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Nothing is out for this thread: its read, and the tell of what the owner has seen. A
    /// read that lands starts the tell in the same step, so there is no gap between them.
    #[cfg(test)]
    pub(crate) fn idle(&self) -> bool {
        !self.reading && self.marking.is_none()
    }

    /// A send is not known to have failed, so Send is not offered.
    pub(super) fn checking(&self) -> bool {
        self.unsure
            .as_ref()
            .is_some_and(|u| u.check != Check::Missing)
    }

    /// The line under the posts: why the last send failed, or that one may not have gone.
    fn said(&self) -> Option<String> {
        if self.sending {
            return None;
        }
        match &self.unsure {
            Some(u) if u.check == Check::Reading => None,
            Some(_) => Some("This may not have sent.".into()),
            None => self.error.clone(),
        }
    }
}

impl State {
    /// Keeps `value` under `key` with the app's settings. A failed write still holds it in
    /// memory for this run, and the reply box says so until a write succeeds (D-605-1).
    pub(super) fn put<T: Serialize + ?Sized>(&mut self, key: &str, value: &T) {
        self.unsaved = crate::prefs::set(&mut self.prefs, key, value).is_err();
    }

    /// Drops `key` from the app's settings, as [`State::put`] does. Nothing to drop is no write.
    pub(super) fn unset(&mut self, key: &str) {
        if self.prefs.contains(key) {
            self.unsaved = self.prefs.remove(key).is_err();
        }
    }
}

/// Where the option answers of thread `id` that got no reply are kept until a read says whether
/// they were taken.
pub(super) fn unsure_answers_key(origin: &str, id: u64) -> String {
    format!("unsure-answers:thread:{origin}:{id}")
}

/// Keeps the option answers of thread `id` that got no reply with the app's settings, or drops
/// the copy when none is left.
pub(super) fn keep_unsure_answers(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else { return };
    let (key, kept) = (unsure_answers_key(&t.origin, id), t.cards.unsure_answers());
    if kept.is_empty() {
        st.unset(&key);
    } else {
        st.put(&key, &kept);
    }
}

/// Keeps the open notes of thread `id`'s question cards with the app's settings, or drops the
/// copy when none is open. Writes only what changed.
pub(super) fn keep_notes(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else { return };
    let (key, kept) = (notes_key(&t.origin, id), t.cards.kept_notes());
    if kept.is_empty() {
        st.unset(&key);
    } else if crate::prefs::get::<Vec<(u64, String)>>(&st.prefs, &key).as_ref() != Some(&kept) {
        st.put(&key, &kept);
    }
}

/// Gives every thread of console `origin` the nav just read: a thread that opened while Home
/// had none (Loading, or Failed) would else keep none, and its `@` list would be empty (t-1155).
/// A nav that names no role, configured or retired, does not replace one that names some.
pub(in crate::ui) fn nav_landed(st: &mut State, origin: &str, nav: &Nav) {
    for (_, s) in st.conversation_screens_mut() {
        if let Screen::Thread(t) = s
            && t.origin == origin
            && (nav.names_a_role() || roles(t.nav.as_ref()).is_empty())
        {
            t.nav = Some(nav.clone());
        }
    }
}

/// The thread's open screen, wherever it is in the stack: not one sliding out of it.
pub(super) fn find(st: &mut State, id: u64) -> Option<&mut Thread> {
    let host = st.nav.entries().iter().rev().copied().find(|host| {
        st.conversation_screens()
            .any(|(i, s)| i == host && matches!(s, Screen::Thread(t) if t.id == id))
    })?;
    st.conversation_screens_mut().find_map(|(i, s)| match s {
        Screen::Thread(t) if *i == host && t.id == id => Some(t),
        _ => None,
    })
}

/// [`find`] for the screen `uid` only.
pub(super) fn find_uid(st: &mut State, id: u64, uid: u64) -> Option<&mut Thread> {
    let open = st.nav.entries().to_vec();
    st.conversation_screens_mut()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if t.id == id && t.uid == uid => Some(t),
            _ => None,
        })
}

/// Reconciles a kept screen with a reply that completed while it was off the stack.
pub(super) fn reconcile_kept_send(st: &State, t: &mut Thread) {
    if !t.sending || t.unsure.is_none() || st.going.contains_key(&(t.origin.clone(), t.id)) {
        return;
    }
    let key = draft_key(&t.origin, t.id);
    let kept = crate::prefs::get::<String>(&st.prefs, &key).unwrap_or_default();
    t.draft = mac_box::restore(st, &key, &kept, st.device.phone);
    t.before = t.draft.text.clone();
    t.picked = mention::Picks::kept(st, &key, &t.draft.text);
    t.mention = mention::restored(st, &key, &t.draft);
    t.files = attach::restored(st, &key);
    t.unsure = crate::prefs::get::<Unsure>(&st.prefs, &unsure_key(&t.origin, t.id));
    t.sending = false;
}

/// Opens thread `id` of the console at `origin`, named `title` until its read lands, with the
/// draft it was left with.
pub(crate) fn open(st: &mut State, origin: String, id: u64, title: String) {
    open_with(st, origin, id, title, None, None);
}

/// Opens thread `id` from search: at the first post that holds `words`, with them marked.
pub(crate) fn open_found(st: &mut State, origin: String, id: u64, title: String, words: &str) {
    open_with(st, origin, id, title, Some(Find::new(words)), None);
}

fn open_with(
    st: &mut State,
    origin: String,
    id: u64,
    title: String,
    find: Option<Find>,
    goto: Option<u64>,
) {
    // A role's sheet opened from the thread stands in its place: whatever opens takes that place.
    super::places::drop_sheet(st);
    if let Screen::Thread(t) = st.conversation_top()
        && t.id == id
        && (find.is_some() || goto.is_some())
    {
        let uid = t.uid();
        super::places::drop_behind(st, uid);
    }
    if let Screen::Thread(t) = st.conversation_top_mut()
        && t.id == id
    {
        if find.is_some() || goto.is_some() {
            t.find = find.or(t.find.take());
            t.goto = goto;
            t.asked = goto.or(t.asked);
            refresh(st, id);
        }
        return;
    }
    let thread = build(st, origin, id, title, find, goto);
    super::open_thread(st, Screen::Thread(thread));
    refresh(st, id);
}

/// Restore conversation state without opening a screen; another host can own it too.
pub(in crate::ui) fn build(
    st: &mut State,
    origin: String,
    id: u64,
    title: String,
    find: Option<Find>,
    goto: Option<u64>,
) -> Thread {
    let nav = home::nav(st).cloned();
    let key = draft_key(&origin, id);
    let kept = crate::prefs::get::<String>(&st.prefs, &key).unwrap_or_default();
    let draft = mac_box::restore(st, &key, &kept, st.device.phone);
    let unsure = crate::prefs::get::<Unsure>(&st.prefs, &unsure_key(&origin, id));
    // A send of this thread still on its way from another screen: Send is held until it answers.
    let sending = unsure
        .as_ref()
        .is_some_and(|u| st.going.get(&(origin.clone(), id)) == Some(&u.send));
    let files = attach::restored(st, &draft_key(&origin, id));
    let cards = cards::Cards::restored(
        crate::prefs::get::<Vec<(u64, cards::Submitted)>>(
            &st.prefs,
            &unsure_answers_key(&origin, id),
        )
        .unwrap_or_default(),
        crate::prefs::get::<Vec<(u64, String)>>(&st.prefs, &notes_key(&origin, id))
            .unwrap_or_default(),
        crate::prefs::get(&st.prefs, &cards::forms_key(&origin, id)).unwrap_or_default(),
    );
    st.opened += 1;
    let picked = mention::Picks::kept(st, &key, &draft.text);
    let mention = mention::restored(st, &key, &draft);
    let mut thread = Thread {
        comment: None,
        origin,
        id,
        uid: st.opened,
        title,
        read: Read::Loading,
        choices: Default::default(),
        first: None,
        last: None,
        before: draft.text.clone(),
        draft,
        nav,
        roster: Vec::new(),
        files,
        sending,
        error: None,
        pending: Picked::default(),
        unsure,
        seq: 0,
        reading: false,
        covered: false,
        marked: 0,
        marking: None,
        opening_mark: 0,
        left: false,
        scroll: Rc::default(),
        pull_armed: true,
        pull_busy: false,
        armed: true,
        away: false,
        seen: 0,
        top: 0.0,
        start: 0.0,
        blank: None,
        more: HashSet::new(),
        roles_open: false,
        detail: HashSet::new(),
        ticks: HashSet::new(),
        rail_open: false,
        subscribers_open: false,
        subscribers_focused: false,
        find,
        quoting: None,
        mention,
        picked,
        goto,
        asked: goto,
        lit: None,
        cards,
        owner: Default::default(),
        editing: None,
        edit_next: None,
    };
    edit::restore(st, &mut thread);
    thread
}

/// Command-R (D-307-1, point 5): the reply box quotes the thread's last post, and takes focus.
/// The root is no post to answer (console-api.md, The root), so a thread of one post is answered
/// whole. A post selected by the owner is not offered yet: the app has no selection.
pub(super) fn quote_last(st: &mut State, tx: &mut Tx) {
    let Screen::Thread(t) = st.conversation_top() else {
        return;
    };
    let id = t.id;
    if edit::blocked(st, id, tx) {
        return focus_reply(st, tx);
    }
    let Screen::Thread(t) = st.conversation_top_mut() else {
        return;
    };
    if let Read::Ready(thread) = &t.read {
        t.quoting = thread
            .posts
            .iter()
            .rev()
            .find(|p| p.kind != "event")
            .map(|p| p.id)
            .filter(|id| t.comment.is_none() && !thread.is_root(*id));
    }
    focus_reply(st, tx);
}

/// Puts the cursor in the open thread's reply box. On iPhone the box is a line standing for the
/// field until it is the focused one, so the card is asked for first (`phone_box`).
pub(super) fn focus_reply(st: &mut State, tx: &mut Tx) {
    if let (true, Screen::Thread(t)) = (st.device.phone, st.conversation_top()) {
        st.boxed = Some(Target::Reply(t.id));
    }
    // Under 900 points Rune's stack drops a focus asked for as a page opens: name the box too.
    st.opened_focus = Some((st.nav.focus_generation(), "reply"));
    tx.focus("reply", true);
}

/// Where thread `t` is, as its bar names it.
pub(super) fn place_of(t: &Thread, thread: &client::Thread) -> String {
    bar::place(t, thread).0
}

/// Reply in thread on post `post` of thread `id` (console-api.md, A post's actions): the reply
/// answers it, and the box keeps what it holds. A root is offered no Reply (`At::root`), but
/// Quote on text in it answers it. Ticket comments have no per-post reply target: a quote
/// there is text in the ticket's one conversation, not an answer to an individual comment.
pub(super) fn answer(st: &mut State, id: u64, post: u64) {
    if let Some(t) = find(st, id) {
        t.quoting = t.comment.is_none().then_some(post);
    }
}

/// Quote (console-api.md, Quoting a part of a post): `quote` goes after what the box holds,
/// with an empty line between, the caret after it, and the reply answers `post`.
pub(super) fn add_quote(st: &mut State, id: u64, post: u64, quote: &str) {
    answer(st, id, post);
    let edit = draft(st, id);
    if !edit.text.is_empty() {
        let tail = edit.text.len() - edit.text.trim_end_matches('\n').len();
        edit.text
            .push_str(&"\n".repeat(2usize.saturating_sub(tail)));
    }
    edit.text.push_str(quote);
    edit.anchor = edit.text.len();
    edit.focus = edit.text.len();
    keep_draft(st, id);
}

/// Pulling starts a new read, even when a timed read is still out.
pub(super) fn pulled(st: &mut State) -> bool {
    let open = st.nav.entries().to_vec();
    let id = open.iter().rev().find_map(|id| {
        st.conversation_screens().find_map(|(screen_id, s)| {
            (*screen_id == *id)
                .then_some(match s {
                    Screen::Thread(t) => Some(t.id),
                    _ => None,
                })
                .flatten()
        })
    });
    let Some(id) = id else { return false };
    let Some(t) = find(st, id) else { return false };
    if !super::pull::pulled(t.scroll.get().0.offset[1], &mut t.pull_armed) || t.pull_busy {
        return false;
    }
    t.pull_busy = true;
    let id = t.id;
    refresh(st, id);
    true
}

mod picks;
mod reads;
mod seen;

use picks::toggle;
pub(super) use picks::{cut_at, draft, keep_draft, roles, sendable};
pub(crate) use picks::{pick, words};
#[cfg(test)]
use reads::landed;
pub(crate) use reads::refresh;
use reads::{bounds, show, title_hit};
pub(super) use reads::{edit_when_read, reread, tick, uncover};
pub(super) use seen::reveal;
use seen::{away, drawn, mark_seen, newest, window};

#[cfg(test)]
pub(crate) mod tests;
