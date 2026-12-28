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
//! A stand-up's thread is laid out, and opens, by `standup`.

use crate::ui::Fit as _;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use rune::{Align, El, LocalTime, ScrollPos, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::markdown::{Case, Dialect, Highlight};
use rune_kit::search::Fold;
use rune_kit::{Button, ButtonVariant, Kit, TextArea};
use serde::Serialize;

pub(super) mod bar;
pub(super) mod edit;
mod finder;
pub(super) mod history;
pub(super) mod keep;
pub(super) mod mention;
pub(super) mod menu;
mod post_link;
pub(crate) mod rail;
mod standup;
pub(super) mod subscribers;
pub(crate) mod tick;
mod unsure;

pub(super) use post_link::fade;
pub(crate) use post_link::open_at;

pub(crate) use finder::Find;
pub(super) use finder::open as find_in;
use unsure::{Check, Unsure, draft_key, notes_key, unsure_key};

use super::attach::{self, Attached, Target};
use super::{
    Device, Screen, State, about, cards, home, image, links, mac_box, mark, post_actions, rich,
};
use crate::client::nav::Nav;
use crate::client::picture::WriteError;
use crate::client::thread::{self as client, Post};

/// Posts shown at once, and revealed per reach of the top (D-299-1).
pub(crate) const WINDOW: usize = 100;
/// Posts by one writer this close together show the mark and name once (Amendment (7)).
const GROUP_MS: i64 = 5 * 60 * 1000;
/// A body longer than this shows its first part and "Show more" (Amendment (2)).
const LONG: usize = 2000;
/// How far above the bottom the view must stand to count as reading back.
const AWAY: f32 = 80.0;
/// Seconds between reads of a thread that is open (console-api.md, Refresh).
pub(crate) const EVERY: f64 = 5.0;

pub(crate) struct Thread {
    pub(crate) origin: String,
    pub(crate) id: u64,
    /// Tells this screen from another of the same thread, opened before or after it: an answer
    /// to a request of another one changes nothing.
    uid: u64,
    /// The title the row that opened it gave, until the read lands.
    pub(super) title: String,
    pub(crate) read: Read,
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
    left: bool,
    /// Where the posts' viewport was last laid out, and the content it was laid out with.
    scroll: Rc<Cell<(ScrollPos, u64)>>,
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

/// [`keep_unsure_answers`] for a thread that is not open: adds `sent` for `post` to the copy
/// kept for the thread of console `origin`.
fn keep_closed_unsure(st: &mut State, origin: &str, id: u64, post: u64, sent: cards::Submitted) {
    let key = unsure_answers_key(origin, id);
    let mut kept =
        crate::prefs::get::<Vec<(u64, cards::Submitted)>>(&st.prefs, &key).unwrap_or_default();
    kept.retain(|(p, _)| *p != post);
    kept.push((post, sent));
    st.put(&key, &kept);
}

/// Gives every thread of console `origin` the nav just read: a thread that opened while Home
/// had none (Loading, or Failed) would else keep none, and its `@` list would be empty (t-1155).
/// A nav that names no role, configured or retired, does not replace one that names some.
pub(in crate::ui) fn nav_landed(st: &mut State, origin: &str, nav: &Nav) {
    for (_, s) in st.screens.iter_mut() {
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
    let open = st.nav.entries().to_vec();
    st.screens
        .iter_mut()
        .filter(|(i, _)| open.contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if t.id == id => Some(t),
            _ => None,
        })
}

/// [`find`] for the screen `uid` only.
pub(super) fn find_uid(st: &mut State, id: u64, uid: u64) -> Option<&mut Thread> {
    find(st, id).filter(|t| t.uid == uid)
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
    if let Screen::Thread(t) = st.top()
        && t.id == id
        && (find.is_some() || goto.is_some())
    {
        let uid = t.uid();
        super::places::drop_behind(st, uid);
    }
    if let Screen::Thread(t) = st.top_mut()
        && t.id == id
    {
        if find.is_some() || goto.is_some() {
            t.find = find.or(t.find.take());
            t.goto = goto;
            refresh(st, id);
        }
        return;
    }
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
    );
    st.opened += 1;
    let picked = mention::Picks::kept(st, &key, &draft.text);
    let mut thread = Thread {
        origin,
        id,
        uid: st.opened,
        title,
        read: Read::Loading,
        first: None,
        last: None,
        before: draft.text.clone(),
        draft,
        nav,
        roster: Vec::new(),
        files,
        sending,
        error: None,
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
        mention: None,
        picked,
        goto,
        lit: None,
        cards,
        owner: Default::default(),
        editing: None,
        edit_next: None,
    };
    edit::restore(st, &mut thread);
    super::open_thread(st, Screen::Thread(thread));
    refresh(st, id);
}

/// Command-R (D-307-1, point 5): the reply box quotes the thread's last post, and takes focus.
/// The root is no post to answer (console-api.md, The root), so a thread of one post is answered
/// whole. A post selected by the owner is not offered yet: the app has no selection.
pub(super) fn quote_last(st: &mut State, tx: &mut Tx) {
    let Screen::Thread(t) = st.top() else {
        return;
    };
    let id = t.id;
    if edit::blocked(st, id, tx) {
        return focus_reply(st, tx);
    }
    let Screen::Thread(t) = st.top_mut() else {
        return;
    };
    if let Read::Ready(thread) = &t.read {
        t.quoting = thread
            .posts
            .iter()
            .rev()
            .find(|p| p.kind != "event")
            .map(|p| p.id)
            .filter(|id| !thread.is_root(*id));
    }
    focus_reply(st, tx);
}

/// Puts the cursor in the open thread's reply box. On iPhone the box is a line standing for the
/// field until it is the focused one, so the card is asked for first (`phone_box`).
pub(super) fn focus_reply(st: &mut State, tx: &mut Tx) {
    if let (true, Screen::Thread(t)) = (st.device.phone, st.top()) {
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
/// Quote on text in it answers it.
pub(super) fn answer(st: &mut State, id: u64, post: u64) {
    if let Some(t) = find(st, id) {
        t.quoting = Some(post);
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

/// The line above the reply box that says whom the reply answers, with Clear.
fn quoted(t: &Thread, k: &Kit) -> Option<El> {
    let Read::Ready(thread) = &t.read else {
        return None;
    };
    let post = thread.posts.iter().find(|p| Some(p.id) == t.quoting)?;
    let id = t.id;
    let first = post.text.lines().next().unwrap_or_default();
    let line = format!("Replying to {}: {first}", home::name(&post.sender));
    Some(
        row()
            .key("quoting")
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                text(line)
                    .font(k.ty.small)
                    .color(k.c.text_muted)
                    .grow(1.0)
                    .min_w(0.0)
                    .fit(k)
                    .key("quoting-line"),
            )
            .child(
                Button::new("Clear")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State| {
                        if let Some(t) = find(st, id) {
                            t.quoting = None;
                        }
                    })
                    .build(k)
                    .key("quoting-clear"),
            ),
    )
}

/// Pulling starts a new read, even when a timed read is still out.
pub(super) fn pulled(st: &mut State) -> bool {
    let open = st.nav.entries().to_vec();
    let id = open.iter().rev().find_map(|id| {
        st.screens.iter().find_map(|(screen_id, s)| {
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

/// Reads the thread again. What is drawn stays until the answer lands.
pub(crate) fn refresh(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    t.seq += 1;
    t.reading = true;
    if let Some(u) = t.unsure.as_mut().filter(|u| u.check != Check::Missing) {
        u.read = Some(t.seq);
    }
    edit::reading(t);
    let (uid, seq, origin) = (t.uid, t.seq, t.origin.clone());
    let words = t
        .find
        .as_ref()
        .map(|f| f.words.clone())
        .filter(|w| !w.is_empty());
    let work = move |fetch: &dyn crate::client::Fetch| match words {
        Some(words) => client::find(fetch, &origin, id, &words),
        None => client::get(fetch, &origin, id),
    };
    let written = menu::written(st, id);
    let started = super::run(st, work, move |st, answer, tx| {
        landed(st, id, (uid, seq), answer.ok(), written, tx);
    });
    read_nav(st, id);
    if !started {
        landed(st, id, (uid, seq), None, written, &mut Tx::default());
    }
}

/// A thread with no nav reads it itself, at each refresh: the `@` list needs its roles even when
/// Home never read one. A read that fails is said, and made again at the next refresh (t-1155).
fn read_nav(st: &mut State, id: u64) {
    let Some(t) = find(st, id).filter(|t| t.nav.is_none()) else {
        return;
    };
    let (uid, origin) = (t.uid, t.origin.clone());
    super::run(
        st,
        move |fetch: &dyn crate::client::Fetch| match crate::client::nav::get(fetch, &origin) {
            Ok(nav) => Ok(nav),
            // No nav: the console's role list still names the roles.
            Err(e) => Err((
                e,
                crate::client::roles::names(fetch, &origin).unwrap_or_default(),
            )),
        },
        move |st, answer, _| {
            let Some(t) = find_uid(st, id, uid).filter(|t| t.nav.is_none()) else {
                return;
            };
            match answer {
                Ok(nav) => t.nav = Some(nav),
                Err((e, names)) => {
                    eprintln!("yard-app: the nav of thread {id} failed to read: {e:?}");
                    if !names.is_empty() {
                        t.roster = names;
                    }
                }
            }
        },
    );
}

/// The answer to read `seq` of screen `uid`, or `None` for none, asked when the owner's follow
/// writes for the thread were `written` in number. A failed read after one that landed keeps what
/// is drawn.
fn landed(
    st: &mut State,
    id: u64,
    (uid, seq): (u64, u64),
    answer: Option<client::Thread>,
    written: u64,
    tx: &mut Tx,
) {
    let now = st.clock;
    // A follow the owner wrote while this read was in flight is newer than what the read says.
    let answer = match answer {
        Some(mut th) if menu::written(st, id) != written => {
            menu::as_written(st, id, &mut th);
            Some(th)
        }
        other => other,
    };
    #[cfg(test)]
    {
        st.thread_answers += 1;
    }
    let find_origin = find_uid(st, id, uid).map(|t| t.origin.clone());
    let writing: std::collections::HashMap<u64, String> = st
        .card_writes
        .iter()
        .filter(|((origin, thread, _), _)| *thread == id && find_origin.as_ref() == Some(origin))
        .map(|((_, _, post), note)| (*post, note.clone()))
        .collect();
    let Some(t) = find_uid(st, id, uid).filter(|t| t.seq == seq) else {
        return;
    };
    t.reading = false;
    t.pull_busy = false;
    let mut sent = false;
    if let Some(u) = t.unsure.as_mut().filter(|u| u.read == Some(seq)) {
        u.read = None;
        u.check = match &answer {
            None => Check::Failed,
            Some(th) if th.posts.iter().any(|p| u.sent(p)) => {
                sent = true;
                Check::Reading
            }
            Some(_) => Check::Missing,
        };
    }
    // A read that failed leaves the old posts on the screen, which say nothing of a Save.
    let landed_read = answer.is_some();
    let opening = !matches!(t.read, Read::Ready(_));
    if opening && let Some(th) = &answer {
        t.opening_mark = th.mark;
    }
    // An answer for words the find bar's field no longer holds sets no marks and no state
    // (D-1516-1); the posts it brings still land.
    let find_current = t.find.as_ref().is_some_and(finder::asks_field);
    if let Some(f) = t.find.as_mut().filter(|_| find_current) {
        finder::answered(f, landed_read);
    }
    let (first, answered) = match answer {
        Some(thread) => {
            let (first, answered) = land(t, thread, find_current, &writing);
            (first.or_else(|| post_link::arrive(t, now, tx)), answered)
        }
        None if matches!(t.read, Read::Ready(_)) => (None, Vec::new()),
        None => {
            t.read = Read::Failed;
            (None, Vec::new())
        }
    };
    match first {
        Some(post) => tx.scroll_into_view(format!("post-{post}")),
        None if opening => standup::open_at_head(t, tx),
        None => {}
    }
    let origin = t.origin.clone();
    if sent && let Some(u) = t.unsure.take() {
        taken(st, id, &u.draft, &u.files, tx);
    }
    // An option answer that got no reply is shown taken: its note and files are done with.
    for sent in answered {
        taken(st, id, &sent.draft, &sent.files, tx);
    }
    keep_unsure_answers(st, id);
    keep_notes(st, id);
    // A send still on its way stays kept even when a read did not find it: it may land yet.
    if find(st, id).is_some_and(|t| t.unsure.is_none() || (!t.checking() && !t.sending)) {
        st.unset(&unsure_key(&origin, id));
    }
    mark_seen(st, id);
    if landed_read {
        edit::read_back(st, id, seq);
    }
    edit_chosen(st, id, tx);
}

/// Edit on a channel entry's root or a Direct message, whose thread `id` was just opened: the
/// edit begins once the thread is read, at once when it is.
pub(super) fn edit_when_read(st: &mut State, id: u64, post: u64, tx: &mut Tx) {
    if let Some(t) = find(st, id) {
        t.edit_next = Some(post);
    }
    focus_reply(st, tx);
    edit_chosen(st, id, tx);
}

/// Begins the edit chosen on a channel entry or a Direct message, once its thread is read and
/// still on top.
fn edit_chosen(st: &mut State, id: u64, tx: &mut Tx) {
    if !matches!(st.top(), Screen::Thread(t) if t.id == id && matches!(t.read, Read::Ready(_))) {
        return;
    }
    if let Some(post) = find(st, id).and_then(|t| t.edit_next.take()) {
        edit::begin(st, id, post, tx);
    }
}

/// A read that landed: the posts are replaced, and the window and the place kept (D-299-1).
/// Returns the first match when the thread opened from search has yet to go to it, and what the
/// option answers it shows taken had sent besides their option. The find bar takes the marks only
/// when `find_current`: its field holds the words the read searched.
fn land(
    t: &mut Thread,
    thread: client::Thread,
    find_current: bool,
    writing: &std::collections::HashMap<u64, String>,
) -> (Option<u64>, Vec<cards::Submitted>) {
    let posts = &thread.posts;
    if t.first.is_none() {
        t.first = posts.get(posts.len().saturating_sub(WINDOW)).map(|p| p.id);
    }
    let newest = posts.last().map_or(0, |p| p.id);
    if !t.away || t.seen == 0 {
        t.seen = newest;
    }
    let mut first = None;
    if let Some(f) = t.find.as_mut().filter(|_| find_current) {
        f.matches = thread.matches.clone();
        f.at = f.at.min(f.matches.len().saturating_sub(1));
        if !f.placed
            && let Some(&post) = f.matches.first()
        {
            f.placed = true;
            first = Some(post);
        }
    }
    t.title = thread.title.clone();
    t.cards.start(&thread);
    let answered = t.cards.settle(&thread, writing);
    if let Some(role) = thread.direct_role() {
        mention::direct_read(t, role);
    }
    t.read = Read::Ready(Box::new(thread));
    if let Some(post) = first {
        show(t, post);
    }
    (first, answered)
}

/// Moves the window to hold `post`, which the view then goes to, and opens it whole: a match
/// past the fold of a long post is drawn and marked. A post outside the window starts a new
/// one, [`WINDOW`] posts from it, so a match early in a long thread never draws every post
/// since; the posts after it are read with "Newer posts" and "Newest". In a stand-up, a post
/// under "What the roles wrote" opens the row instead.
fn show(t: &mut Thread, post: u64) {
    t.more.insert(post);
    let Read::Ready(thread) = &t.read else {
        return;
    };
    if let Some(folded) = standup::apart(thread, post) {
        t.roles_open |= folded;
        return;
    }
    let posts = &thread.posts;
    let Some(at) = posts.iter().position(|p| p.id == post) else {
        return;
    };
    let (from, to) = bounds(t.first, t.last, posts);
    if at < from || at >= to {
        let end = at + WINDOW;
        t.first = Some(post);
        t.last = (end < posts.len()).then(|| posts[end - 1].id);
    }
}

/// The window's first and one past its last post, as places in `posts`.
fn bounds(first: Option<u64>, last: Option<u64>, posts: &[Post]) -> (usize, usize) {
    let from = first
        .and_then(|f| posts.iter().position(|p| p.id >= f))
        .unwrap_or(0);
    let to = last
        .and_then(|l| posts.iter().rposition(|p| p.id <= l))
        .map_or(posts.len(), |i| i + 1);
    (from, to.max(from))
}

/// Whether the title holds every word of the search, as a hit on the title alone does. A title
/// that holds only some of the words, with the rest in the posts, is not one.
fn title_hit(t: &Thread) -> bool {
    t.find.as_ref().is_some_and(|f| {
        let words = words(&f.words);
        !words.is_empty()
            && words
                .iter()
                .all(|w| !super::search::matched(&t.title, &[w]).is_empty())
    })
}

/// Reads the thread on top again every [`EVERY`] seconds, unless its last read has not landed. A
/// thread another screen covers is not read (console-api.md, Refresh).
pub(super) fn tick(st: &mut State) -> bool {
    let id = match st.top() {
        Screen::Thread(t) if !t.reading => t.id,
        _ => return false,
    };
    refresh(st, id);
    true
}

/// The thread on top was kept for a place gone back to, or carried to one: it reads at once,
/// with a read out or not, and its schedule starts from now (console-api.md, Refresh).
pub(super) fn reread(st: &mut State) {
    let Screen::Thread(t) = st.top_mut() else {
        return;
    };
    t.covered = false;
    let id = t.id;
    refresh(st, id);
    st.thread_due = None;
}

/// Runs each frame: marks each thread under another screen as covered, and reads a covered
/// thread at once when it is on top again, since it read nothing while covered. Returns whether
/// a read started.
pub(super) fn uncover(st: &mut State) -> bool {
    let top = *st.nav.top();
    for (i, screen) in st.screens.iter_mut() {
        if let Screen::Thread(t) = screen
            && *i != top
        {
            t.covered = true;
        }
    }
    let id = match st.top_mut() {
        Screen::Thread(t) if t.covered => {
            if t.reading {
                // A read out may predate the cover: stay covered, so the next frame after it
                // lands reads again.
                return false;
            }
            t.covered = false;
            t.id
        }
        _ => return false,
    };
    refresh(st, id);
    true
}

/// The posts in the window.
fn window<'a>(t: &Thread, posts: &'a [Post]) -> &'a [Post] {
    let (from, to) = bounds(t.first, t.last, posts);
    &posts[from..to]
}

/// What the posts' viewport holds, as a number: it changes with the window and when the read
/// lands, so a place reported for older content is told from one for this.
fn drawn(t: &Thread) -> u64 {
    match &t.read {
        Read::Ready(thread) => {
            let (from, to) = bounds(t.first, t.last, &thread.posts);
            // The window moving to other posts of the same count is another content.
            ((from as u64) << 32) | ((to - from) as u64 + 1)
        }
        _ => 0,
    }
}

/// Runs each frame: when the thread drawn is scrolled to its top and older posts are left,
/// shows the next [`WINDOW`] above and keeps the post that was at the top where it is. A
/// stand-up's head is above its window, so there every older post shows, under the head, and the
/// head is what keeps its place.
pub(super) fn reveal(st: &mut State, tx: &mut Tx) -> bool {
    let Screen::Thread(t) = st.top_mut() else {
        return false;
    };
    let Read::Ready(thread) = &t.read else {
        return false;
    };
    let (at, laid) = t.scroll.get();
    // The place reported is of the content drawn now, not of what the posts replaced.
    if laid != drawn(t) {
        return false;
    }
    if at.offset[1] > 1.0 {
        t.armed = true;
        return false;
    }
    // With no overflow the view is at the top and nothing can move it, so it never re-arms.
    if !t.armed && at.max[1] > 0.0 {
        return false;
    }
    let (from, _) = bounds(t.first, t.last, &thread.posts);
    if from == 0 {
        return false;
    }
    let (first, kept) = match &thread.standup {
        Some(_) => (0, standup::TOP.to_owned()),
        None => (
            from.saturating_sub(WINDOW),
            format!("post-{}", thread.posts[from].id),
        ),
    };
    t.first = Some(thread.posts[first].id);
    t.armed = false;
    tx.keep_on_screen(kept);
    true
}

fn away(st: &mut State, id: u64, far: bool) {
    let Some(uid) = find(st, id).map(|t| t.uid) else {
        return;
    };
    if super::places::restoring(st, uid) {
        return;
    }
    let Some(t) = find(st, id) else {
        return;
    };
    t.away = far;
    if !far && let Read::Ready(thread) = &t.read {
        t.seen = thread.posts.last().map_or(0, |p| p.id);
    }
    mark_seen(st, id);
}

/// Tells `yardd` the newest post the owner has seen, when it has not been told. One tell is out
/// at a time; a failed one is made again with the next read. The first one is the opening, and
/// carries the read's `mark`; a post read on screen after it sends 0, which clears no mark.
fn mark_seen(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    if t.left || t.marking.is_some() || t.seen <= t.marked {
        return;
    }
    let (uid, post, origin) = (t.uid, t.seen, t.origin.clone());
    let mark = if t.marked == 0 { t.opening_mark } else { 0 };
    t.marking = Some(post);
    let work = move |fetch: &dyn crate::client::Fetch| client::seen(fetch, &origin, id, post, mark);
    let started = super::run(st, work, move |st, answer, _| {
        let Some(t) = find_uid(st, id, uid) else {
            return;
        };
        t.marking = None;
        if answer.is_ok() {
            t.marked = t.marked.max(post);
            // The owner may have seen more while it was out.
            mark_seen(st, id);
        }
    });
    if !started && let Some(t) = find(st, id) {
        t.marking = None;
    }
}

fn newest(st: &mut State, id: u64, tx: &mut Tx) {
    if let Some(t) = find(st, id)
        && t.last.take().is_some()
        && let Read::Ready(thread) = &t.read
    {
        // The window stopped short of the newest: it is the newest posts again.
        t.first = thread
            .posts
            .get(thread.posts.len().saturating_sub(WINDOW))
            .map(|p| p.id);
    }
    away(st, id, false);
    tx.scroll_to_bottom("thread-posts");
}

/// Sends the draft as a reply: uploads each file attached, then writes the reply with them once
/// every upload has gone. The draft stays until the console takes it, and a failed upload
/// leaves the reply unsent. The box's Send never answers a question card, whatever option is
/// picked on it: that is the card's own Send answer ([`send_answer`]).
///
/// The send is kept, by thread, before the request goes out (D-475-1): whichever screen of the
/// thread is open when the answer comes, or none, the answer settles it.
pub(crate) fn send(st: &mut State, id: u64) {
    if edit::active(st, id) {
        return edit::save(st, id, false);
    }
    send_as(st, id, Sending::Reply, false);
}

/// What [`send_as`] sends.
#[derive(Clone, Copy)]
enum Sending {
    /// The reply box's draft.
    Reply,
    /// The option picked on a question, with its card's note.
    Answer,
    /// The close of question `post` with its card's note alone.
    Close(u64),
}

/// The question card's Send answer: the option picked on it, the card's own note, and the
/// files attached in the box; the box's draft stays (t-1166). Nothing goes with no option picked.
pub(crate) fn send_answer(st: &mut State, id: u64, tx: &mut Tx) {
    if edit::blocked(st, id, tx) {
        return;
    }
    send_as(st, id, Sending::Answer, false);
}

/// A card's Close with note: the card's own note and the files attached in the box, choosing
/// nothing; the box's draft stays, as for [`send_answer`].
pub(crate) fn send_close(st: &mut State, id: u64, post: u64, tx: &mut Tx) {
    if edit::blocked(st, id, tx) {
        return;
    }
    send_as(st, id, Sending::Close(post), false);
}

/// Sends the draft, or a card's write as `send` says; `again` when it is the one sent by itself
/// after sign-in, which is not sent a third time.
fn send_as(st: &mut State, id: u64, send: Sending, again: bool) {
    let reply = matches!(send, Sending::Reply);
    let now = (st.device.now)();
    let wake = attach::waker(st.handle.clone());
    let dir = st.attached.clone();
    let Some(t) = find(st, id) else {
        return;
    };
    // A card's write takes the box's files, which wait while the box holds an edit.
    if !reply && t.editing.is_some() {
        return;
    }
    if reply && t.editing.is_none() {
        mention::finish(t);
        t.before = t.draft.text.clone();
        // A name the send settled is kept with the draft, so a retry after a restart tags it.
        keep_draft(st, id);
    }
    let Some(t) = find(st, id) else {
        return;
    };
    let draft = rich::to_markdown(edit::reply_draft(t));
    let nav = t.nav.clone();
    let sendable = sendable(nav.as_ref(), edit::reply_draft(t));
    let tags = mention::tags(t);
    let words = sendable.trim().to_owned();
    // The card written to, with the option picked on it; none for a close.
    let card: Option<(u64, Option<String>)> = match send {
        Sending::Reply => None,
        Sending::Answer => match &t.cards.pick {
            Some((post, key)) => Some((*post, Some(key.clone()))),
            None => return,
        },
        Sending::Close(post) => Some((post, None)),
    };
    // A card's note is its own field, not the reply box's draft (t-1166): the draft stays in
    // the box. Files attached in the box still go with it.
    let sent_note = card.as_ref().map(|(post, _)| {
        t.cards
            .kept_notes()
            .into_iter()
            .find(|(p, _)| p == post)
            .map(|(_, note)| note)
            .unwrap_or_default()
    });
    let (draft, words) = match &card {
        Some((post, _)) => (String::new(), t.cards.note(*post)),
        None => (draft, words),
    };
    let empty = match &card {
        None => words.is_empty() && t.files.is_empty(),
        Some((_, option)) => option.is_none() && words.is_empty(),
    };
    if empty || t.sending || t.checking() {
        return;
    }
    t.sending = true;
    t.error = None;
    t.unsure = None;
    if let Some((post, _)) = &card {
        t.cards.begin(*post);
        keep_unsure_answers(st, id);
    }
    let Some(t) = find(st, id) else { return };
    let (uid, origin) = (t.uid, t.origin.clone());
    let files = t.files.clone();
    let quoting = t.quoting;
    // Inside a Direct conversation a reply is to its role (t-1147).
    let addressee = match &t.read {
        Read::Ready(thread) => thread.direct_role.clone(),
        _ => None,
    };
    let kept = origin.clone();
    let key = unsure_key(&origin, id);
    let thread = (origin.clone(), id);
    // A plain reply is kept, by thread, before the request goes out: a screen opened while it is
    // out, or after a restart, holds Send and reads back. A card's write is the cards'.
    let number = if card.is_none() {
        st.sends += 1;
        let unsure = Unsure {
            draft: draft.clone(),
            words: words.clone(),
            files: Vec::new(),
            attached: files.len(),
            at: now,
            send: st.sends,
            check: Check::Reading,
            read: None,
        };
        st.put(&key, &unsure);
        st.going.insert(thread.clone(), st.sends);
        if let Some(t) = find(st, id) {
            t.unsure = Some(unsure);
        }
        st.sends
    } else {
        st.unset(&key);
        0
    };
    let sent = words.clone();
    let carded = card.clone();
    let card_key = carded.as_ref().map(|(post, _)| (kept.clone(), id, *post));
    if let Some(key) = &card_key {
        st.card_writes
            .insert(key.clone(), sent_note.clone().unwrap_or_default());
    }
    let cleanup_key = card_key.clone();
    let passkey = std::sync::Arc::clone(&st.passkey);
    let (going, mine) = (thread.clone(), thread);
    let work = move |fetch: &dyn crate::client::Fetch| {
        let up = attach::upload(fetch, &origin, dir.as_deref(), &files, now, &wake);
        let wrote = match (&up.failed, &card) {
            (Some(_), _) => None,
            (None, Some((post, None))) => {
                Some(client::close(fetch, &origin, *post, &sent, &up.all()))
            }
            (None, Some((post, Some(key)))) => Some(client::answer(
                fetch,
                &*passkey,
                &origin,
                *post,
                key,
                &sent,
                &up.all(),
            )),
            (None, None) => Some(client::reply(
                fetch,
                &origin,
                id,
                &sent,
                &up.all(),
                quoting,
                &tags,
                addressee.as_deref(),
            )),
        };
        (up, wrote)
    };
    let started = super::run(st, work, move |st, (up, wrote), tx| {
        let to = Target::Reply(id);
        if let Some(key) = &card_key
            && st.card_writes.get(key) == sent_note.as_ref()
        {
            st.card_writes.remove(key);
        }
        let open = find_uid(st, id, uid).is_some();
        // Whether the kept send is still this one: a read-back may have settled it already.
        let ours = number != 0
            && crate::prefs::get::<Unsure>(&st.prefs, &key).is_some_and(|u| u.send == number);
        if number != 0 && st.going.get(&going) == Some(&number) {
            st.going.remove(&going);
        }
        if number != 0 {
            // Whichever screen of the thread is open now, its Send is held no longer.
            if let Some(t) = find(st, id) {
                t.sending = false;
            }
        } else if let Some(t) = find_uid(st, id, uid) {
            t.sending = false;
        }
        if open {
            attach::uploaded(st, to, &up);
        } else {
            attach::uploaded_closed(st, &draft_key(&kept, id), &up);
        }
        let ids = up.all();
        let settle = |st: &mut State| {
            if ours {
                st.unset(&key);
                if let Some(t) = find(st, id) {
                    t.unsure = None;
                }
            }
        };
        match wrote {
            // An upload failed: its chip says why and offers Retry.
            None => settle(st),
            Some(Ok(())) => {
                settle(st);
                if let Some((post, option)) = &carded {
                    let sent = sent_note.as_deref().unwrap_or_default();
                    if find(st, id).is_some() {
                        cards::closed(st, id, *post, sent);
                    } else {
                        let key = notes_key(&kept, id);
                        if let Some(mut notes) =
                            crate::prefs::get::<Vec<(u64, String)>>(&st.prefs, &key)
                        {
                            notes.retain(|(p, note)| *p != *post || note != sent);
                            if notes.is_empty() {
                                st.unset(&key);
                            } else {
                                st.put(&key, &notes);
                            }
                        }
                    }
                    if option.is_some()
                        && let Some(t) = find(st, id)
                    {
                        t.cards.pick = None;
                    }
                }
                taken(st, id, &draft, &ids, tx)
            }
            // A card's write nothing answered: the console may have it. The read that follows says.
            // Its files keep their ids: if it was taken they are its files, and if not they
            // are still unused.
            Some(Err(WriteError::NoAnswer)) if carded.is_some() => {
                if let Some((post, option)) = &carded {
                    let post = *post;
                    let sent = cards::Submitted {
                        close: option.is_none(),
                        draft,
                        note: sent_note.unwrap_or_default(),
                        files: ids,
                        at: now,
                    };
                    if find(st, id).is_some() {
                        cards::unsure(st, id, post, sent);
                    } else {
                        // The thread closed while the answer was out: keep what it sent for
                        // the read that follows the next visit.
                        keep_closed_unsure(st, &kept, id, post, sent);
                    }
                }
            }
            // Nothing answered: the console may have it. The kept send stays, with the files it
            // carried; the screen of the thread open now, if any, reads back, and one opened
            // later reads back on opening.
            Some(Err(WriteError::NoAnswer)) => {
                if ours && let Some(mut unsure) = crate::prefs::get::<Unsure>(&st.prefs, &key) {
                    unsure.files = ids;
                    st.put(&key, &unsure);
                    if let Some(t) = find(st, id) {
                        t.unsure = Some(unsure);
                    }
                    refresh(st, id);
                }
            }
            Some(Err(WriteError::SignIn)) if !again => {
                settle(st);
                let then: super::signin::Again = Box::new(move |st, signed| {
                    if signed {
                        send_as(st, id, send, true);
                    } else if let Some(t) = find_uid(st, id, uid) {
                        t.error = Some(WriteError::SignIn.line());
                    }
                });
                super::signin::refused(st, then);
            }
            Some(Err(e)) => {
                settle(st);
                if open {
                    attach::forget_ids(st, to);
                }
                match &carded {
                    Some((post, None)) => cards::close_refused(st, id, *post, e.line()),
                    Some((post, Some(_))) => cards::refused(st, id, *post, e.line()),
                    None => {
                        if let Some(t) = find(st, id) {
                            t.error = Some(e.line());
                        }
                    }
                }
            }
        }
    });
    if !started {
        if let Some(key) = cleanup_key {
            st.card_writes.remove(&key);
        }
        st.going.remove(&mine);
        if number != 0 {
            st.unset(&unsure_key(&mine.0, id));
        }
        if let Some(t) = find(st, id) {
            t.sending = false;
            t.unsure = None;
            t.error = Some(WriteError::NoAnswer.line());
        }
    }
}

/// The console has the reply that `sent` was the draft of: that draft is done with, unless the
/// owner has written on since, whether or not the thread is still open.
pub(super) fn taken(st: &mut State, id: u64, sent: &str, files: &[u64], tx: &mut Tx) {
    if let Some(t) = find(st, id) {
        let origin = t.origin.clone();
        let editing = t.editing.is_some();
        let draft = edit::reply_draft(t);
        if rich::to_markdown(draft) == sent {
            *draft = TextEdit::default();
            if !editing {
                t.before.clear();
                t.picked.clear();
            }
        }
        t.quoting = None;
        edit::drop_quote(st, &origin, id);
        attach::sent(st, Target::Reply(id), files);
        newest(st, id, tx);
        refresh(st, id);
        forget(st, &origin, id, sent);
    } else if let Some(origin) = st.kept() {
        edit::drop_quote(st, &origin, id);
        attach::sent_closed(st, &draft_key(&origin, id), files);
        forget(st, &origin, id, sent);
    }
}

/// The files of thread `id`'s draft, and where they are kept.
pub(super) fn files(st: &mut State, id: u64) -> Option<(String, &mut Vec<Attached>)> {
    find(st, id).map(|t| (attach::key(&draft_key(&t.origin, id)), &mut t.files))
}

/// Whether thread `id`'s reply is sending.
pub(super) fn busy(st: &mut State, id: u64) -> bool {
    find(st, id).is_some_and(|t| t.sending)
}

/// Drops the kept copy of a draft when it is the one `sent`.
fn forget(st: &mut State, origin: &str, id: u64, sent: &str) {
    let key = draft_key(origin, id);
    if crate::prefs::get::<String>(&st.prefs, &key).as_deref() == Some(sent) {
        st.unset(&key);
        st.unset(&mention::picked_key(&key));
    }
}

/// The roles the nav names: what `@role` makes a pill of.
pub(super) fn roles(nav: Option<&Nav>) -> Vec<String> {
    nav.map(|n| n.roles.keys().cloned().collect())
        .unwrap_or_default()
}

/// What `edit` sends ([`rich::sendable`]), with the roles and names of `nav`.
pub(super) fn sendable(nav: Option<&Nav>, edit: &TextEdit) -> String {
    let names = nav.map(Nav::display_names).unwrap_or_default();
    rich::sendable(edit, &roles(nav), &names)
}

/// The draft of thread `id`, or a spare one when the thread has closed under an edit.
pub(super) fn draft(st: &mut State, id: u64) -> &mut TextEdit {
    let State {
        screens,
        spare,
        nav,
        ..
    } = st;
    screens
        .iter_mut()
        .filter(|(i, _)| nav.entries().contains(i))
        .find_map(|(_, s)| match s {
            Screen::Thread(t) if t.id == id => Some(&mut t.draft),
            _ => None,
        })
        .unwrap_or(spare)
}

/// [`draft`] for the reply box, which wants a closure over any borrow of the state.
fn edits(id: u64) -> impl for<'a> Fn(&'a mut State) -> &'a mut TextEdit + 'static {
    move |st| {
        let phone = st.device.phone;
        let edit = draft(st, id);
        rich::ensure(edit, phone);
        edit
    }
}

/// Converts what was just typed (app.md, The box on the Mac), then keeps the draft with the app's
/// settings as the Markdown it would send, so leaving the thread or the app does not lose it.
pub(super) fn keep_draft(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    // The iPhone's plain box opens the `@` list as the rich one does.
    let at = mention::opened_at(t);
    mention::follow(t, &t.before.clone());
    if t.draft.is_rich() {
        // The `@` of the list this box opened is where a name typed from it begins.
        let names = t
            .nav
            .as_ref()
            .map(|n| n.display_names())
            .unwrap_or_default();
        let roles = mention::offered(t, roles(t.nav.as_ref()));
        if rich::typed(&mut t.draft, &t.before, &roles, &names, at) {
            // The name the list was open on is picked: the list is done with.
            mention::picked(t);
        }
    }
    t.before = t.draft.text.clone();
    if t.editing.is_some() {
        return edit::keep(st, id);
    }
    let words = rich::to_markdown(&t.draft);
    let (key, pills) = (draft_key(&t.origin, id), rich::pills(&t.draft));
    let picked = mention::keep_picked(t);
    mac_box::keep_pills(st, &key, &words, pills);
    let picked_key = mention::picked_key(&key);
    if picked.is_empty() {
        st.unset(&picked_key);
    } else {
        st.put(&picked_key, &picked);
    }
    if words.is_empty() {
        st.unset(&key);
    } else {
        st.put(&key, &words);
    }
}

/// The time on a post, "12:10"; the day is on the day line above it.
fn hm(at: i64) -> String {
    let t = super::local(at);
    format!("{:02}:{:02}", t.hour, t.minute)
}

/// The calendar day of `at` in the device's zone, as a number of days.
fn day(at: i64) -> i64 {
    let t: LocalTime = super::local(at);
    (at / 1000 + t.offset as i64).div_euclid(86_400)
}

/// A day line: "Wed 2 Dec 2026".
fn day_line(at: i64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    let t = super::local(at);
    let stamp = crate::time::format_local(t);
    let date = stamp.rsplit_once(' ').map_or(stamp.as_str(), |(d, _)| d);
    format!("{} {date} {}", DAYS[day(at).rem_euclid(7) as usize], t.year)
}

/// The first part of a long body: up to [`LONG`] bytes, cut at a line end.
fn cut(body: &str) -> Option<&str> {
    cut_at(body, LONG)
}

/// The first part of `body` when it is longer than `long` bytes, cut at a line end.
pub(super) fn cut_at(body: &str, long: usize) -> Option<&str> {
    if body.len() <= long {
        return None;
    }
    let mut end = long;
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    let head = &body[..end];
    Some(head.rfind('\n').map_or(head, |n| &head[..n]))
}

fn toggle(
    set: impl Fn(&mut Thread) -> &mut HashSet<u64> + 'static,
    id: u64,
    post: u64,
) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, id) {
            let open = set(t);
            if !open.remove(&post) {
                open.insert(post);
            }
        }
    }
}

/// [`toggle`] for the rest of a long post or a card's detail, which grows downwards: once opened,
/// the posts stop following their foot, the post holds its place, and a short thread keeps the
/// blank over its posts (console-api.md, "Text cut short"). On close the "Show more" keyed `back`
/// is brought into view by the least scroll and takes focus.
fn unfold(
    set: fn(&mut Thread) -> &mut HashSet<u64>,
    id: u64,
    post: u64,
    back: Option<String>,
) -> impl Fn(&mut State, &mut Tx) + 'static {
    move |st: &mut State, tx: &mut Tx| {
        toggle(set, id, post)(st);
        let Some(t) = find(st, id) else { return };
        if set(t).contains(&post) {
            t.blank.get_or_insert((t.start - t.top).max(0.0));
            tx.release_stick_bottom("thread-posts");
            tx.keep_on_screen(format!("post-{post}"));
        } else {
            if t.more.is_empty() && t.detail.is_empty() {
                t.blank = None;
            }
            if let Some(more) = &back {
                // The pressed button keeps focus, so asking for focus alone scrolls nothing.
                tx.focus_when_shown(more.clone(), true);
                tx.scroll_into_view(more.clone());
            }
        }
    }
}

/// The words of a query, as search splits them: punctuation separates words.
pub(crate) fn words(query: &str) -> Vec<&str> {
    query
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

/// The marks on a post that holds the find bar's words: each one, the post stepped to drawn as
/// the current one, keyed `mark-<post>-<n>`.
fn marks(t: &Thread, p: &Post, shown: &str) -> Vec<(Vec<std::ops::Range<usize>>, Highlight)> {
    let Some(f) = t.find.as_ref().filter(|f| f.matches.contains(&p.id)) else {
        return Vec::new();
    };
    let current = f.matches.get(f.at) == Some(&p.id);
    let dialect = Dialect::new().html_as_text(true);
    let case = Case::Folded(Fold::default());
    let mut found: Vec<_> = words(&f.words)
        .into_iter()
        .flat_map(|w| rune_kit::markdown::find_with(shown, w, case, dialect))
        .collect();
    found.sort_by_key(|r| r.first().map(|r| r.start));
    found
        .into_iter()
        .enumerate()
        .map(|(i, r)| {
            let mark = if current {
                Highlight::current()
            } else {
                Highlight::new()
            };
            (r, mark.key(format!("mark-{}-{i}", p.id)))
        })
        .collect()
}

/// The post's text, and whether its tick went after its last word.
fn body(t: &Thread, p: &Post, k: &Kit) -> (El, bool) {
    let open = t.more.contains(&p.id);
    let shown = match cut(&p.text) {
        Some(head) if !open => head,
        _ => p.text.as_str(),
    };
    let ticket_repo = match &t.read {
        Read::Ready(r) => r.ticket_repo.as_deref(),
        _ => None,
    };
    let known = links::Known::of(t.nav.as_ref(), ticket_repo, p.repo.as_deref());
    let shown = links::link(shown, &known);
    let ticked = (tick::carries(p) && !image::has_tile(&p.files))
        .then(|| tick::after_last_word(&shown))
        .flatten();
    let (shown, ticked) = match ticked {
        Some((s, mark)) => (s, Some(mark)),
        None => (shown, None),
    };
    let mut markdown = links::drawn(&shown).highlights(marks(t, p, &shown));
    if let Some(mark) = ticked {
        let keep = !super::tables::fitted(&shown);
        markdown = tick::hook(markdown, t, p, k, mark, keep);
    }
    let build = if ticked.is_some() {
        super::tables::build_hooked
    } else {
        super::tables::build
    };
    let doc = super::code::Doc::new(format!("post-{}", p.id));
    let doc = match cut(&p.text) {
        Some(_) if !open => doc.cut_from(&p.text),
        _ => doc,
    };
    let markdown = crate::ui::theme::select_tree(build(markdown, &shown, doc, k), k);
    let mut out = col().w_full().min_w(0.0).gap(4.0).child(
        el().key(format!("body-{}", p.id))
            .w_full()
            .min_w(0.0)
            .on_selection_change(post_actions::selected(at(t, p)))
            .child(markdown),
    );
    if cut(&p.text).is_some() {
        out = out.child(
            row().child(
                Button::new(if open { "Show less" } else { "Show more" })
                    .variant(ButtonVariant::Ghost)
                    .on_press(unfold(
                        |t| &mut t.more,
                        t.id,
                        p.id,
                        Some(format!("more-{}", p.id)),
                    ))
                    .build(k)
                    .key(format!("more-{}", p.id)),
            ),
        );
    }
    if let (true, Some(detail)) = (p.alert(), &p.detail) {
        let open = t.detail.contains(&p.id);
        out = out.child(
            row().child(
                super::wrapping(
                    (if open {
                        "Hide the detail"
                    } else {
                        "Show the detail"
                    })
                    .to_owned(),
                    k,
                    |b| {
                        b.variant(ButtonVariant::Ghost).on_press(unfold(
                            |t| &mut t.detail,
                            t.id,
                            p.id,
                            None,
                        ))
                    },
                )
                .key(format!("show-detail-{}", p.id)),
            ),
        );
        if open {
            out = out.child(
                text(detail.clone())
                    .font(k.ty.mono)
                    .color(k.c.text_muted)
                    .wrap()
                    .key(format!("detail-{}", p.id)),
            );
        }
    }
    (out, ticked.is_some())
}

/// The tick on a folded question card, in place of the plain check: the owner's answer's tick,
/// the same bare check as under a post (`tick.rs`).
pub(super) fn tick_mark(t: &Thread, p: &Post, k: &Kit) -> El {
    tick::glyph(t, p, k)
}

/// One post: the writer's mark, name and time over the text, or the text alone when it follows
/// the same writer within five minutes.
fn post(t: &Thread, p: &Post, grouped: bool, k: &Kit, phone: bool) -> El {
    let key = format!("post-{}", p.id);
    if p.kind == "event" {
        return col().key(key).w_full().py(4.0).child(
            text(p.text.clone())
                .font(k.ty.small)
                .color(k.c.text_faint)
                .wrap()
                .w_full()
                .align(Align::Center),
        );
    }
    let mut out = row()
        .key(key)
        .w_full()
        .gap(10.0)
        .pt(if grouped { 2.0 } else { 10.0 });
    let side = el().w(28.0);
    out = match grouped {
        true => out.child(side),
        false => {
            let nav = t.nav.as_ref();
            let picture = nav.and_then(|n| n.drawn(&p.sender));
            let drawn = mark::view(
                nav.and_then(|n| n.mark(&p.sender)),
                picture,
                &p.sender,
                28.0,
                false,
                k,
            );
            out.child(side.child(image::face::button(drawn, &p.sender, picture, 28.0)))
        }
    };
    let mut main = col().grow(1.0).min_w(0.0).gap(2.0);
    if !grouped {
        let mut head = row()
            .gap(6.0)
            .center_y()
            .child(
                text(home::name(&p.sender))
                    .font(k.ty.ui_medium)
                    .color(k.c.text_base),
            )
            .child(text(hm(p.at)).font(k.ty.small).color(k.c.text_faint));
        if let Some(dismiss) = super::owner_cards::header(t, p, k) {
            head = head.w_full().child(el().grow(1.0)).child(dismiss);
        }
        main = main.child(head);
    }
    let (mut said, ticked) = match (&t.read, &p.question) {
        (Read::Ready(thread), Some(q)) => (cards::question(t, thread, p, q, k, phone), false),
        _ => body(t, p, k),
    };
    if p.edited {
        said = said.child(history::mark(t.id, p.id, k, phone));
    }
    if let Some(c) = super::owner_cards::controls(t, p, k) {
        said = said.child(c);
    }
    let at = at(t, p);
    if let Some(files) = image::on_post(&t.origin, at, &p.files, k) {
        said = said.child(files);
    }
    if tick::carries(p) && !ticked {
        said = said.child(tick::own_line(t, p, k));
    }
    if let Some(chips) = post_actions::chips(at, &p.reactions, k) {
        said = said.child(chips);
    }
    let said = said.children(tick::saids(t, p, k));
    let label = format!(
        "{}: {}",
        home::name(&p.sender),
        p.text.lines().next().unwrap_or_default()
    );
    let row = post_link::dress(t, p.id, out.child(main.child(said)), k);
    post_actions::wrap(at, label, row, k)
}

/// Post `p` of thread `t`, for its actions.
fn at(t: &Thread, p: &Post) -> post_actions::At {
    post_actions::At {
        thread: t.id,
        post: p.id,
        entry: false,
        root: matches!(&t.read, Read::Ready(th) if th.is_root(p.id)),
        direct: false,
    }
}

/// The posts of `shown` that `keep` takes, with a line for each day and runs of one writer
/// grouped. `above` is the time of the post drawn before these, and is left at the last one's.
fn posts(
    t: &Thread,
    shown: &[Post],
    keep: impl Fn(&Post) -> bool,
    above: &mut Option<i64>,
    k: &Kit,
    phone: bool,
) -> El {
    let mut out = col().w_full().gap(2.0);
    let mut last: Option<&Post> = None;
    // An answer that chose an option shows on its question's card, not as a post.
    let folded = match &t.read {
        Read::Ready(thread) => cards::folded(thread, shown),
        _ => HashSet::new(),
    };
    for p in shown.iter().filter(|p| keep(p) && !folded.contains(&p.id)) {
        let new_day = above.replace(p.at).is_none_or(|at| day(at) != day(p.at));
        if new_day {
            out = out.child(
                row()
                    .key(format!("day-{}", p.id))
                    .w_full()
                    .pt(12.0)
                    .pb(4.0)
                    .gap(8.0)
                    .center_y()
                    .child(el().grow(1.0).h(1.0).fill(k.c.border_muted).a11y_hidden())
                    .child(
                        text(day_line(p.at))
                            .font(k.ty.small_medium)
                            .color(k.c.text_muted),
                    )
                    .child(el().grow(1.0).h(1.0).fill(k.c.border_muted).a11y_hidden()),
            );
        }
        let grouped = !new_day
            && p.kind != "event"
            && last.is_some_and(|l| {
                l.kind != "event" && l.sender == p.sender && p.at - l.at <= GROUP_MS
            });
        out = out.child(post(t, p, grouped, k, phone));
        last = Some(p);
    }
    out
}

/// The foot of a window that stops short of the newest post: "Newer posts" adds the next
/// [`WINDOW`], "Newest" goes to the newest.
fn newer(t: &Thread, k: &Kit) -> Option<El> {
    let id = t.id;
    t.last?;
    Some(
        row()
            .w_full()
            .gap(8.0)
            .pt(12.0)
            .child(
                Button::new("Newer posts")
                    .on_press(move |st: &mut State| more_newer(st, id))
                    .build(k)
                    .key("newer-posts"),
            )
            .child(
                Button::new("Newest")
                    .variant(ButtonVariant::Ghost)
                    .on_press(move |st: &mut State, tx: &mut Tx| newest(st, id, tx))
                    .build(k)
                    .key("newest-posts"),
            ),
    )
}

/// Adds the next [`WINDOW`] posts to the foot of a window that stops short of the newest.
fn more_newer(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    let Read::Ready(thread) = &t.read else {
        return;
    };
    let Some(last) = t.last else {
        return;
    };
    let posts = &thread.posts;
    let end = posts
        .iter()
        .rposition(|p| p.id <= last)
        .map_or(0, |i| i + 1)
        + WINDOW;
    t.last = (end < posts.len()).then(|| posts[end - 1].id);
}

/// The first block of the scroll: "About <ticket>: <title>", a link, and the "Continues" and "Continued in" lines.
/// No title and no members: a thread on screen draws no title, and the subscribers are not in
/// this block (console-api.md, The thread's bar; D-734-1).
fn top(thread: Option<&client::Thread>, k: &Kit, phone: bool) -> El {
    let mut out = col().key("thread-top").w_full().gap(4.0).pt(12.0).pb(4.0);
    let Some(thread) = thread else {
        return out;
    };
    let line = |words: String, key: &str| {
        text(words)
            .font(k.ty.small)
            .color(k.c.text_muted)
            .wrap()
            .key(key)
    };
    if let Some(ticket) = &thread.ticket {
        out = out.child(
            match about::words(Some(ticket), thread.ticket_title.as_deref()) {
                Some(words) => {
                    about::link("thread-about".into(), ticket.clone(), words, true, k, phone)
                }
                None => line(format!("About {ticket}."), "thread-about"),
            },
        );
    }
    if let Some(c) = &thread.continues {
        out = out.child(line(format!("Continues {}.", c.title), "thread-continues"));
    }
    for c in &thread.continued_in {
        out = out.child(line(
            format!("Continued in {}.", c.title),
            "thread-continued-in",
        ));
    }
    out
}

/// The reply box: two lines growing with its text, and Send. Return sends on a hardware keyboard and
/// makes a new line on a touch one, where Send sends.
fn reply(t: &Thread, k: &Kit, device: &Device) -> El {
    let id = t.id;
    let to = Target::Reply(id);
    let editing = t.editing.is_some();
    let (placeholder, label) = match editing {
        true => ("Edit your post".to_owned(), "Edit your post"),
        false => (bar::placeholder(t, device.phone), "Reply"),
    };
    let field = TextArea::new(&t.draft)
        .selection_color(crate::ui::theme::selection(k))
        .auto_grow(2, 64)
        .width(None)
        .placeholder(placeholder)
        .label(label)
        .return_inserts_newline(cfg!(target_os = "ios"))
        .on_edit(edits(id))
        .on_change(move |st: &mut State, _: &mut Tx| keep_draft(st, id))
        .on_submit(move |st: &mut State, _: &mut Tx| send(st, id))
        .on_input_paste(
            move |st: &mut State, c: &rune::ClipboardContent, tx: &mut Tx| {
                mac_box::paste(st, to, c) || attach::paste(st, to, c, tx)
            },
        );
    let field = match device.phone {
        true => super::phone_box::area(field, to, device),
        false => mac_box::area(field, to, 2, device),
    };
    let field = field.build(k).key("reply");
    let mut out = col()
        .key("reply-box")
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(4.0)
        .on_drop_files(move |st: &mut State, paths, tx| attach::dropped(st, Some(to), paths, tx))
        .child(el().w_full().h(1.0).fill(k.c.border_muted).a11y_hidden());
    if device.unsaved {
        out = out.child(
            text("Could not save to this device: drafts are not kept if the app quits.")
                .font(k.ty.small)
                .color(k.c.text_muted)
                .wrap()
                .key("unsaved"),
        );
    }
    out = out.children(edit::head(t, k));
    if !editing && let Some(line) = t.said() {
        out = out.child(
            text(line)
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("send-error"),
        );
    }
    if !editing && let Some(line) = quoted(t, k) {
        out = out.child(line);
    }
    out = out.children(mention::panel(t, k));
    // The draft's files wait with it while the box holds an edit.
    let chips = match editing {
        true => None,
        false => attach::chips(&t.files, to, t.sending, k),
    };
    let empty = t.draft.text.trim().is_empty() && t.files.is_empty();
    // Send sends the reply only: a picked option is answered by its card's own Send answer.
    let ready = match editing {
        true => edit::ready(t),
        false => !t.sending && !t.checking() && !empty,
    };
    if device.phone {
        return out.child(super::phone_box::reply(t, field, chips, ready, device, k));
    }
    out = out.children(chips);
    let press = move |st: &mut State| send(st, id);
    let button = match editing {
        true => rune_kit::Button::new("Save")
            .variant(rune_kit::ButtonVariant::Contrast)
            .disabled(!ready)
            .on_press(press)
            .build(k),
        false => super::icons::send("Send")
            .disabled(!ready)
            .on_press(press)
            .build(k),
    };
    let button = button.key("send");
    let parts = mac_box::Parts {
        to,
        edit: &t.draft,
        field,
        send: button,
        sending: t.sending,
        attach: !editing,
    };
    out.child(mac_box::view(parts, device, k))
}

pub(crate) fn view(t: &Thread, k: &Kit, back: bool, device: &Device) -> El {
    let id = t.id;
    let ready = match &t.read {
        Read::Ready(thread) => Some(&**thread),
        _ => None,
    };
    let mut content = col().w_full().grow(1.0).px(16.0).pb(12.0);
    content = match t.blank {
        Some(blank) => content.pt(blank),
        None => content.justify_end(),
    };
    content = content
        .child(el().key("posts-start").w_full().h(0.0).on_layout(
            move |st: &mut State, [_, y, _, _]: [f32; 4]| {
                if let Some(t) = find(st, id) {
                    t.start = y;
                }
            },
        ))
        .children(t.pull_busy.then(|| {
            row().w_full().justify_center().py(8.0).child(
                rune_kit::Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("thread-pull-spinner"),
            )
        }))
        .child(top(ready, k, device.phone));
    content = match &t.read {
        Read::Ready(thread) => {
            let shown = window(t, &thread.posts);
            let drawn = match &thread.standup {
                Some(s) => standup::view(t, thread, s, shown, k, device.phone),
                None => posts(t, shown, |_| true, &mut None, k, device.phone),
            };
            content.child(drawn).children(newer(t, k))
        }
        Read::Loading => content.child(
            text("Loading")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .pt(12.0)
                .key("thread-loading"),
        ),
        Read::Failed => content.child(
            col()
                .pt(12.0)
                .gap(8.0)
                .child(
                    text("Could not read this thread")
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .key("thread-error"),
                )
                .child(
                    row().child(
                        Button::new("Try again")
                            .on_press(move |st: &mut State| refresh(st, id))
                            .build(k)
                            .key("thread-try-again"),
                    ),
                ),
        ),
    };
    let scroll = Rc::clone(&t.scroll);
    let laid = drawn(t);
    let list = col()
        .key("thread-posts")
        .w_full()
        .h_full()
        .scroll(ScrollSpec::stick_bottom())
        .always_bounce_y(true)
        .keyboard_dismiss_mode(rune::KeyboardDismissMode::OnDrag)
        .scroll_anchor()
        .on_layout(move |st: &mut State, [_, y, _, _]: [f32; 4]| {
            if let Some(t) = find(st, id) {
                t.top = y;
            }
        })
        .on_scroll_offset(move |at: ScrollPos| scroll.set((at, laid)))
        .on_scroll_tail_gap(AWAY, move |st: &mut State, far| away(st, id, far))
        .child(content);
    let newest_id = ready.and_then(|th| th.posts.last()).map_or(0, |p| p.id);
    let mut middle = el()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(super::card::follow(list, device));
    if t.away && newest_id > t.seen {
        middle = middle.child(
            row()
                .pin(Some(0.0), None, Some(0.0), Some(12.0))
                .child(el().grow(1.0))
                .child(
                    Button::new("New messages")
                        .on_press(move |st: &mut State, tx: &mut Tx| newest(st, id, tx))
                        .build(k)
                        .key("new-messages"),
                )
                .child(el().grow(1.0)),
        );
    }
    col()
        .key("thread")
        .w_full()
        .h_full()
        // Escape closes the thread as its bar's Close does. A menu, a list or an edit that is
        // open takes Escape first (console-api.md, The thread beside its channel, Closing).
        .on_escape(|st: &mut State, _: &mut Tx| crate::ui::places::close_thread(st))
        .child(bar::bar(
            t,
            ready,
            back,
            device.pane[0] >= crate::ui::WIDE,
            k,
            device,
        ))
        .child(middle)
        .children(finder::bar(t, k))
        .child(reply(t, k, device))
}

#[cfg(test)]
pub(crate) mod tests;
