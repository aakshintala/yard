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

use crate::ui::Fit as _;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;

use rune::{Align, El, LocalTime, ScrollPos, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::markdown::{Case, Dialect, Highlight};
use rune_kit::search::Fold;
use serde::{Deserialize, Serialize};
use rune_kit::{Button, ButtonVariant, Kit, TextArea};

pub(super) mod bar;
mod finder;
pub(super) mod keep;
pub(super) mod mention;
pub(super) mod menu;
pub(crate) mod tick;
pub(crate) mod rail;
mod post_link;

pub(super) use post_link::fade;
pub use post_link::open_at;

pub use finder::Find;
pub(super) use finder::open as find_in;

use super::attach::{self, Attached, Target};
use super::{Device, Screen, State, cards, home, image, links, mac_box, mark, post_actions, rich};
use crate::client::nav::Nav;
use crate::client::picture::WriteError;
use crate::client::thread::{self as client, Post};

/// Posts shown at once, and revealed per reach of the top (D-299-1).
pub const WINDOW: usize = 100;
/// Posts by one writer this close together show the mark and name once (Amendment (7)).
const GROUP_MS: i64 = 5 * 60 * 1000;
/// A body longer than this shows its first part and "Show more" (Amendment (2)).
const LONG: usize = 2000;
/// How far above the bottom the view must stand to count as reading back.
const AWAY: f32 = 80.0;
/// Seconds between reads of a thread that is open (console-api.md, Refresh).
pub const EVERY: f64 = 5.0;

pub struct Thread {
    pub origin: String,
    pub id: u64,
    /// Tells this screen from another of the same thread, opened before or after it: an answer
    /// to a request of another one changes nothing.
    uid: u64,
    /// The title the row that opened it gave, until the read lands.
    pub(super) title: String,
    pub read: Read,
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
    pub draft: TextEdit,
    /// The draft's text as the last change left it, which typed Markdown is read against.
    before: String,
    /// The files attached to the draft.
    pub files: Vec<Attached>,
    pub sending: bool,
    /// Why the last reply, or Move (`bar/moving.rs`), was not done.
    error: Option<String>,
    /// A reply that got no answer, until a read says whether it went through.
    unsure: Option<Unsure>,
    /// Bumped by each read of this thread; an older answer changes nothing.
    seq: u64,
    pub reading: bool,
    /// Another screen has been drawn over it since it was last on top: it reads nothing while
    /// covered, and reads once when it is on top again ([`uncover`]).
    covered: bool,
    /// The newest post `yardd` has been told the owner has seen, and the one being told now.
    marked: u64,
    marking: Option<u64>,
    /// Where the posts' viewport was last laid out, and the content it was laid out with.
    scroll: Rc<Cell<(ScrollPos, u64)>>,
    /// Whether reaching the top may reveal more: not again until the view has left the top,
    /// since the frame after a reveal still reports the old place.
    armed: bool,
    /// Whether the owner has scrolled up from the newest post.
    away: bool,
    /// The newest post seen at the foot: a newer one while away shows "New messages".
    seen: u64,
    /// Long posts opened with "Show more".
    more: HashSet<u64>,
    /// Cards whose detail is open.
    detail: HashSet<u64>,
    /// Ticks whose words a long press has opened.
    ticks: HashSet<u64>,
    /// Its rail's panel is dropped under the bar (`rail.rs`).
    rail_open: bool,
    /// The find bar's words, while it is open.
    find: Option<Find>,
    /// The post the reply in the box quotes (Command-R): the reply carries it as `reply_to`.
    pub(super) quoting: Option<u64>,
    /// The role list the Mac reply's `@` has open (`mention.rs`).
    mention: Option<mention::Mention>,
    /// The post a `#<n>` opened the thread at, until a read holding it lands, and the one
    /// marked, with the time its mark goes (app.md, Links in a post).
    goto: Option<u64>,
    lit: Option<(u64, f64)>,
    /// What the owner has done to the thread's question and form cards.
    pub(super) cards: super::cards::Cards,
    /// The controls on `yardd`'s cards to the owner: a write out, and what the last came to.
    pub(super) owner: super::owner_cards::Owner,
}

pub enum Read {
    Loading,
    Ready(Box<client::Thread>),
    Failed,
}

/// A reply sent and not yet known to have arrived: on its way, or with no answer
/// (console-api.md, Amendment 2026-12-07 (17), "A send that got no answer").
///
/// It belongs to the thread, not to one screen of it (D-475-1): it is kept with the app's
/// settings, beside the draft, before the request goes out, so a screen of the thread opened
/// again, or after a restart, holds Send and reads back before a retry is offered.
#[derive(Serialize, Deserialize)]
struct Unsure {
    /// The draft as it stood, and what was sent of it.
    draft: String,
    words: String,
    /// The ids of the files it carried (D-319-1).
    #[serde(default)]
    files: Vec<u64>,
    /// How many files it carried. Their ids are known only once the answer is lost, so until
    /// then a restarted app matches the post by this count.
    #[serde(default)]
    attached: usize,
    /// When the send started, on the device's clock.
    at: i64,
    /// The number of the send, so its answer settles this one and not a later one.
    #[serde(default)]
    send: u64,
    #[serde(skip)]
    check: Check,
    /// The read that checks it.
    #[serde(skip)]
    read: Option<u64>,
}

#[derive(PartialEq, Default)]
enum Check {
    /// Waiting for a read of the thread.
    #[default]
    Reading,
    /// The read failed: the next one checks again.
    Failed,
    /// The thread was read and holds no such post.
    Missing,
}

impl Thread {
    pub(super) fn uid(&self) -> u64 {
        self.uid
    }

    /// Why the last reply was not sent.
    #[cfg(test)]
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Nothing is out for this thread: its read, and the tell of what the owner has seen. A
    /// read that lands starts the tell in the same step, so there is no gap between them.
    pub fn idle(&self) -> bool {
        !self.reading && self.marking.is_none()
    }

    /// A send is not known to have failed, so Send is not offered.
    pub(super) fn checking(&self) -> bool {
        self.unsure.as_ref().is_some_and(|u| u.check != Check::Missing)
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

/// Where the draft of thread `id` of the console at `origin` is kept between visits and launches.
fn draft_key(origin: &str, id: u64) -> String {
    format!("draft:thread:{origin}:{id}")
}

/// Where the reply of thread `id` that got no answer is kept until a read says whether it went
/// through.
fn unsure_key(origin: &str, id: u64) -> String {
    format!("unsure:thread:{origin}:{id}")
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

/// Where the open notes of thread `id`'s question cards are kept until a read shows each card
/// answered (t-1166).
fn notes_key(origin: &str, id: u64) -> String {
    format!("card-notes:thread:{origin}:{id}")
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
    let mut kept = crate::prefs::get::<Vec<(u64, cards::Submitted)>>(&st.prefs, &key)
        .unwrap_or_default();
    kept.retain(|(p, _)| *p != post);
    kept.push((post, sent));
    st.put(&key, &kept);
}

/// Gives every thread of console `origin` the nav just read: a thread that opened while Home
/// had none (Loading, or Failed) would else keep none, and its `@` list would be empty (t-1155).
/// A nav that names no role does not replace one that names some.
pub(in crate::ui) fn nav_landed(st: &mut State, origin: &str, nav: &Nav) {
    for (_, s) in st.screens.iter_mut() {
        if let Screen::Thread(t) = s
            && t.origin == origin
            && (!nav.roles.is_empty() || roles(t.nav.as_ref()).is_empty())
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

/// Opens thread `id` of the console at `origin`, named `title` until its read lands, with the
/// draft it was left with.
pub fn open(st: &mut State, origin: String, id: u64, title: String) {
    open_with(st, origin, id, title, None, None);
}

/// Opens thread `id` from search: at the first post that holds `words`, with them marked.
pub fn open_found(st: &mut State, origin: String, id: u64, title: String, words: &str) {
    open_with(st, origin, id, title, Some(Find::new(words)), None);
}

fn open_with(st: &mut State, origin: String, id: u64, title: String, find: Option<Find>, goto: Option<u64>) {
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
        crate::prefs::get::<Vec<(u64, cards::Submitted)>>(&st.prefs, &unsure_answers_key(&origin, id))
            .unwrap_or_default(),
        crate::prefs::get::<Vec<(u64, String)>>(&st.prefs, &notes_key(&origin, id)).unwrap_or_default(),
    );
    st.opened += 1;
    let thread = Thread {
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
        scroll: Rc::default(),
        armed: true,
        away: false,
        seen: 0,
        more: HashSet::new(),
        detail: HashSet::new(),
        ticks: HashSet::new(),
        rail_open: false,
        find,
        quoting: None,
        mention: None,
        goto,
        lit: None,
        cards,
        owner: Default::default(),
    };
    super::open_thread(st, Screen::Thread(thread));
    refresh(st, id);
}

/// Command-R (D-307-1, point 5): the reply box quotes the thread's last post, and takes focus.
/// The root is no post to answer (console-api.md, The root), so a thread of one post is answered
/// whole. A post selected by the owner is not offered yet: the app has no selection.
pub(super) fn quote_last(st: &mut State, tx: &mut Tx) {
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
        edit.text.push_str(&"\n".repeat(2usize.saturating_sub(tail)));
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

/// Reads the thread again. What is drawn stays until the answer lands.
pub fn refresh(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    t.seq += 1;
    t.reading = true;
    if let Some(u) = t.unsure.as_mut().filter(|u| u.check != Check::Missing) {
        u.read = Some(t.seq);
    }
    let (uid, seq, origin) = (t.uid, t.seq, t.origin.clone());
    let words = t.find.as_ref().map(|f| f.words.clone()).filter(|w| !w.is_empty());
    let work = move |fetch: &dyn crate::client::Fetch| match words {
        Some(words) => client::find(fetch, &origin, id, &words),
        None => client::get(fetch, &origin, id),
    };
    let started = super::run(st, work, move |st, answer, tx| {
        landed(st, id, (uid, seq), answer.ok(), tx);
    });
    read_nav(st, id);
    if !started {
        landed(st, id, (uid, seq), None, &mut Tx::default());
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
            Err(e) => Err((e, crate::client::roles::names(fetch, &origin).unwrap_or_default())),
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

/// The answer to read `seq` of screen `uid`, or `None` for none. A failed read after one that
/// landed keeps what is drawn.
fn landed(st: &mut State, id: u64, (uid, seq): (u64, u64), answer: Option<client::Thread>, tx: &mut Tx) {
    let now = st.clock;
    let Some(t) = find_uid(st, id, uid).filter(|t| t.seq == seq) else {
        return;
    };
    t.reading = false;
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
    let (first, answered) = match answer {
        Some(thread) => {
            let (first, answered) = land(t, thread);
            (first.or_else(|| post_link::arrive(t, now, tx)), answered)
        }
        None if matches!(t.read, Read::Ready(_)) => (None, Vec::new()),
        None => {
            t.read = Read::Failed;
            (None, Vec::new())
        }
    };
    if let Some(post) = first {
        tx.scroll_into_view(format!("post-{post}"));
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
}

impl Unsure {
    /// Whether `p` is the owner's post that the send made.
    fn sent(&self, p: &Post) -> bool {
        let mut files: Vec<u64> = p.files.iter().map(|f| f.id).collect();
        let mut mine = self.files.clone();
        files.sort_unstable();
        mine.sort_unstable();
        // The ids are not kept yet (the app went away before the answer): the count stands in.
        let same = if mine.is_empty() && self.attached > 0 { files.len() == self.attached } else { files == mine };
        p.sender == "owner" && p.at >= self.at && p.text.trim() == self.words && same
    }
}

/// A read that landed: the posts are replaced, and the window and the place kept (D-299-1).
/// Returns the first match when the thread opened from search has yet to go to it, and what the
/// option answers it shows taken had sent besides their option.
fn land(t: &mut Thread, thread: client::Thread) -> (Option<u64>, Vec<cards::Submitted>) {
    let posts = &thread.posts;
    if t.first.is_none() {
        t.first = posts.get(posts.len().saturating_sub(WINDOW)).map(|p| p.id);
    }
    let newest = posts.last().map_or(0, |p| p.id);
    if !t.away || t.seen == 0 {
        t.seen = newest;
    }
    let mut first = None;
    if let Some(f) = t.find.as_mut() {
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
    let answered = t.cards.settle(&thread);
    t.read = Read::Ready(Box::new(thread));
    if let Some(post) = first {
        show(t, post);
    }
    (first, answered)
}

/// Moves the window to hold `post`, which the view then goes to, and opens it whole: a match
/// past the fold of a long post is drawn and marked. A post outside the window starts a new
/// one, [`WINDOW`] posts from it, so a match early in a long thread never draws every post
/// since; the posts after it are read with "Newer posts" and "Newest".
fn show(t: &mut Thread, post: u64) {
    t.more.insert(post);
    let Read::Ready(thread) = &t.read else {
        return;
    };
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
/// shows the next [`WINDOW`] above and keeps the post that was at the top where it is.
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
    let top = thread.posts.get(from).map(|p| p.id);
    t.first = Some(thread.posts[from.saturating_sub(WINDOW)].id);
    t.armed = false;
    if let Some(top) = top {
        tx.keep_on_screen(format!("post-{top}"));
    }
    true
}

fn away(st: &mut State, id: u64, far: bool) {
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
/// at a time; a failed one is made again with the next read.
fn mark_seen(st: &mut State, id: u64) {
    let Some(t) = find(st, id) else {
        return;
    };
    if t.marking.is_some() || t.seen <= t.marked {
        return;
    }
    let (uid, post, origin) = (t.uid, t.seen, t.origin.clone());
    t.marking = Some(post);
    let work = move |fetch: &dyn crate::client::Fetch| client::seen(fetch, &origin, id, post);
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
        t.first = thread.posts.get(thread.posts.len().saturating_sub(WINDOW)).map(|p| p.id);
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
pub fn send(st: &mut State, id: u64) {
    send_as(st, id, false, false);
}

/// The question card's Send answer: the option picked on it, the card's own note, and the
/// files attached in the box; the box's draft stays (t-1166). Nothing goes with no option picked.
pub fn send_answer(st: &mut State, id: u64) {
    send_as(st, id, true, false);
}

/// Sends the draft, as the answer to the option picked when `answer`; `again` when it is the
/// one sent by itself after sign-in, which is not sent a third time.
fn send_as(st: &mut State, id: u64, answer: bool, again: bool) {
    let now = (st.device.now)();
    let wake = attach::waker(st.handle.clone());
    let dir = st.attached.clone();
    let Some(t) = find(st, id) else {
        return;
    };
    let draft = rich::to_markdown(&t.draft);
    let tags = rich::tags(&t.draft);
    let words = draft.trim().to_owned();
    let pick = if answer { t.cards.pick.clone() } else { None };
    if answer && pick.is_none() {
        return;
    }
    // An answer's note is its card's own field, not the reply box's draft (t-1166): the draft
    // stays in the box. Files attached in the box still go with it.
    let (draft, words) = match &pick {
        Some((post, _)) => (String::new(), t.cards.note(*post)),
        None => (draft, words),
    };
    if (words.is_empty() && t.files.is_empty() && pick.is_none()) || t.sending || t.checking() {
        return;
    }
    t.sending = true;
    t.error = None;
    t.unsure = None;
    if let Some((post, _)) = &pick {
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
    // out, or after a restart, holds Send and reads back. An answer to an option is the cards'.
    let number = if pick.is_none() {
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
    let picked = pick.clone();
    let passkey = std::sync::Arc::clone(&st.passkey);
    let (going, mine) = (thread.clone(), thread);
    let work = move |fetch: &dyn crate::client::Fetch| {
        let up = attach::upload(fetch, &origin, dir.as_deref(), &files, now, &wake);
        let wrote = match (&up.failed, &pick) {
            (Some(_), _) => None,
            (None, Some((post, key))) => Some(client::answer(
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
        let open = find_uid(st, id, uid).is_some();
        // Whether the kept send is still this one: a read-back may have settled it already.
        let ours = number != 0 && crate::prefs::get::<Unsure>(&st.prefs, &key).is_some_and(|u| u.send == number);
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
                if picked.is_some()
                    && let Some(c) = find(st, id).map(|t| &mut t.cards)
                {
                    c.pick = None;
                }
                taken(st, id, &draft, &ids, tx)
            }
            // An answer nothing answered: the console may have it. The read that follows says.
            // Its files keep their ids: if it was taken they are its files, and if not they
            // are still unused.
            Some(Err(WriteError::NoAnswer)) if picked.is_some() => {
                if let Some(post) = picked.as_ref().map(|(post, _)| *post) {
                    let sent = cards::Submitted {
                        draft,
                        note: words,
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
                        send_as(st, id, answer, true);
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
                if let Some((post, _)) = &picked {
                    cards::refused(st, id, *post, e.line());
                } else if let Some(t) = find(st, id) {
                    t.error = Some(e.line());
                }
            }
        }
    });
    if !started {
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
        if rich::to_markdown(&t.draft) == sent {
            t.draft = TextEdit::default();
            t.before.clear();
        }
        t.quoting = None;
        attach::sent(st, Target::Reply(id), files);
        newest(st, id, tx);
        refresh(st, id);
        forget(st, &origin, id, sent);
    } else if let Some(origin) = st.kept() {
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
    }
}

/// The roles the nav names: what `@role` makes a pill of.
pub(super) fn roles(nav: Option<&Nav>) -> Vec<String> {
    nav.map(|n| n.roles.keys().cloned().collect()).unwrap_or_default()
}

/// The draft of thread `id`, or a spare one when the thread has closed under an edit.
pub(super) fn draft(st: &mut State, id: u64) -> &mut TextEdit {
    let State {
        screens, spare, nav, ..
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
        rich::typed(&mut t.draft, &t.before, &roles(t.nav.as_ref()), at);
    }
    t.before = t.draft.text.clone();
    let words = rich::to_markdown(&t.draft);
    let (key, pills) = (draft_key(&t.origin, id), rich::pills(&t.draft));
    mac_box::keep_pills(st, &key, &words, pills);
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
    format!(
        "{} {date} {}",
        DAYS[day(at).rem_euclid(7) as usize],
        t.year
    )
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

fn toggle(set: impl Fn(&mut Thread) -> &mut HashSet<u64> + 'static, id: u64, post: u64) -> impl Fn(&mut State) + 'static {
    move |st: &mut State| {
        if let Some(t) = find(st, id) {
            let open = set(t);
            if !open.remove(&post) {
                open.insert(post);
            }
        }
    }
}

/// The words of a query, as search splits them: punctuation separates words.
pub fn words(query: &str) -> Vec<&str> {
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
        markdown = tick::hook(markdown, t, p, k, mark);
    }
    let markdown = markdown.build(k);
    let mut out = col()
        .w_full()
        .min_w(0.0)
        .gap(4.0)
        .child(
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
                    .on_press(toggle(|t| &mut t.more, t.id, p.id))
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
                    (if open { "Hide the detail" } else { "Show the detail" }).to_owned(),
                    k,
                    |b| {
                        b.variant(ButtonVariant::Ghost)
                            .on_press(toggle(|t| &mut t.detail, t.id, p.id))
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
fn post(t: &Thread, p: &Post, grouped: bool, k: &Kit) -> El {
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
    let mut out = row().key(key).w_full().gap(10.0).pt(if grouped { 2.0 } else { 10.0 });
    let side = el().w(28.0);
    out = match grouped {
        true => out.child(side),
        false => {
            let nav = t.nav.as_ref();
            out.child(side.child(mark::view(
                nav.and_then(|n| n.mark(&p.sender)),
                nav.and_then(|n| n.picture(&p.sender)),
                &p.sender,
                28.0,
                false,
                k,
            )))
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
        (Read::Ready(thread), Some(q)) => (cards::question(t, thread, p, q, k), false),
        _ => body(t, p, k),
    };
    if let Some(c) = super::owner_cards::controls(t, p, k) {
        said = said.child(c);
    }
    if let Some(files) = image::on_post(&t.origin, &p.files, k) {
        said = said.child(files);
    }
    if tick::carries(p) && !ticked {
        said = said.child(tick::own_line(t, p, k));
    }
    let at = at(t, p);
    if let Some(chips) = post_actions::chips(at, &p.reactions, k) {
        said = said.child(chips);
    }
    let said = said.children(tick::saids(t, p, k));
    let label = format!("{}: {}", home::name(&p.sender), p.text.lines().next().unwrap_or_default());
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

/// The posts in the window, with a line for each day and runs of one writer grouped.
fn posts(t: &Thread, shown: &[Post], k: &Kit) -> El {
    let mut out = col().w_full().gap(2.0);
    let mut last: Option<&Post> = None;
    // An answer that chose an option shows on its question's card, not as a post.
    let folded = match &t.read {
        Read::Ready(thread) => cards::folded(thread, shown),
        _ => HashSet::new(),
    };
    for p in shown.iter().filter(|p| !folded.contains(&p.id)) {
        let new_day = last.is_none_or(|l| day(l.at) != day(p.at));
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
                    .child(text(day_line(p.at)).font(k.ty.small_medium).color(k.c.text_muted))
                    .child(el().grow(1.0).h(1.0).fill(k.c.border_muted).a11y_hidden()),
            );
        }
        let grouped = !new_day
            && p.kind != "event"
            && last.is_some_and(|l| {
                l.kind != "event" && l.sender == p.sender && p.at - l.at <= GROUP_MS
            });
        out = out.child(post(t, p, grouped, k));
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
    let end = posts.iter().rposition(|p| p.id <= last).map_or(0, |i| i + 1) + WINDOW;
    t.last = (end < posts.len()).then(|| posts[end - 1].id);
}

/// The first block of the scroll: "About <ticket>." and the "Continues" and "Continued in" lines.
/// No title and no members: a thread on screen draws no title, and the subscribers are not in
/// this block (console-api.md, The thread's bar; D-734-1).
fn top(thread: Option<&client::Thread>, k: &Kit) -> El {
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
        out = out.child(line(format!("About {ticket}."), "thread-about"));
    }
    if let Some(c) = &thread.continues {
        out = out.child(line(format!("Continues {}.", c.title), "thread-continues"));
    }
    for c in &thread.continued_in {
        out = out.child(line(format!("Continued in {}.", c.title), "thread-continued-in"));
    }
    out
}

/// The reply box: two lines growing with its text, and Send. Return sends on a hardware keyboard and
/// makes a new line on a touch one, where Send sends.
fn reply(t: &Thread, k: &Kit, device: &Device) -> El {
    let id = t.id;
    let to = Target::Reply(id);
    let field = TextArea::new(&t.draft)
        .auto_grow(2, 64)
        .width(None)
        .placeholder(bar::placeholder(t, device.phone))
        .label("Reply")
        .return_inserts_newline(cfg!(target_os = "ios"))
        .on_edit(edits(id))
        .on_change(move |st: &mut State, _: &mut Tx| keep_draft(st, id))
        .on_submit(move |st: &mut State, _: &mut Tx| send(st, id))
        .on_input_paste(move |st: &mut State, c: &rune::ClipboardContent, tx: &mut Tx| {
            mac_box::paste(st, to, c) || attach::paste(st, to, c, tx)
        });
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
    if let Some(line) = t.said() {
        out = out.child(
            text(line)
                .font(k.ty.small)
                .color(k.c.danger.fg)
                .wrap()
                .key("send-error"),
        );
    }
    if let Some(line) = quoted(t, k) {
        out = out.child(line);
    }
    out = out.children(mention::panel(t, k));
    let chips = attach::chips(&t.files, to, t.sending, k);
    let empty = t.draft.text.trim().is_empty() && t.files.is_empty();
    // Send sends the reply only: a picked option is answered by its card's own Send answer.
    let ready = !t.sending && !t.checking() && !empty;
    if device.phone {
        return out.child(super::phone_box::reply(t, field, chips, ready, device, k));
    }
    out = out.children(chips);
    let send = super::icons::send("Send")
        .disabled(!ready)
        .on_press(move |st: &mut State| send(st, id))
        .build(k)
        .key("send");
    let parts = mac_box::Parts {
        to,
        edit: &t.draft,
        field,
        send,
        sending: t.sending,
    };
    out.child(mac_box::view(parts, device, k))
}

pub fn view(t: &Thread, k: &Kit, back: bool, device: &Device) -> El {
    let id = t.id;
    let ready = match &t.read {
        Read::Ready(thread) => Some(&**thread),
        _ => None,
    };
    let mut content = col().w_full().grow(1.0).justify_end().px(16.0).pb(12.0).child(top(ready, k));
    content = match &t.read {
        Read::Ready(thread) => content
            .child(posts(t, window(t, &thread.posts), k))
            .children(newer(t, k)),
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
        .keyboard_dismiss_mode(rune::KeyboardDismissMode::OnDrag)
        .scroll_anchor()
        .on_scroll_offset(move |at: ScrollPos| scroll.set((at, laid)))
        .on_scroll_tail_gap(AWAY, move |st: &mut State, far| away(st, id, far))
        .child(content);
    let newest_id = ready.and_then(|th| th.posts.last()).map_or(0, |p| p.id);
    let mut middle = el().w_full().grow(1.0).min_h(0.0).child(super::card::follow(list, device));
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
        .child(bar::bar(t, ready, back, device.pane[0] >= crate::ui::WIDE, k, device))
        .child(middle)
        .children(finder::bar(t, k))
        .child(reply(t, k, device))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Arc;

    use rune::{Key, Runtime};

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, WIDE, compare, has, home_settled, kept, placeholder, press, read, rect, runtime,
        texts, until,
    };

    /// Home read from `fake`, with thread `id` opened over it and read.
    pub(crate) fn opened(fake: &Arc<Fake>, size: (f32, f32), id: u64) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(move |st, _| open(st, KEPT.into(), id, "Opened".into()));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !matches!(t.read, Read::Loading) && t.idle())
        });
        rt
    }

    /// The writes to thread `id`, by the part of the address after `/api/topics/{id}/`.
    fn writes(fake: &Fake, id: u64, what: &str) -> Vec<serde_json::Value> {
        let tail = format!("/api/topics/{id}/{what}");
        fake.written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with(&tail))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect()
    }

    fn draft_text(rt: &mut Runtime<State>) -> String {
        read(rt, |st| shown(st).map(|t| t.draft.text.clone()).unwrap_or_default())
    }

    #[test]
    fn the_reply_box_starts_empty_with_its_empty_text() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        assert_eq!(draft_text(&mut rt), "");
        assert_eq!(placeholder(&rt, "reply").as_deref(), Some("Message #identities"));
    }

    /// Opens thread 10 on `size` with Home unread and every nav read failing.
    fn opened_without_nav(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        fake.fail_reads("/api/nav", Some(500));
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(move |st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !matches!(t.read, Read::Loading) && t.idle())
        });
        rt
    }

    fn type_in_reply(rt: &mut Runtime<State>, words: &str) {
        crate::ui_tests::tap(rt, "reply");
        rt.frame(1.0 / 60.0);
        for c in words.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    #[test]
    fn a_typed_at_on_the_phone_lists_the_roles_while_the_nav_is_missing_and_a_retry_reads_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_without_nav(&fake, PHONE);
        assert!(read(&mut rt, |st| shown(st).unwrap().nav.is_none()), "the nav was to be missing");
        type_in_reply(&mut rt, "@");
        // No nav: the console's role list stands in, and a row picks a role.
        assert!(has(&rt, "reply-panel"), "a typed @ opens no list on the phone");
        assert!(has(&rt, "reply-choice-flywheel"), "the list does not name the roles of /api/roles");
        crate::ui_tests::tap(&mut rt, "reply-choice-flywheel");
        assert_eq!(read(&mut rt, |st| shown(st).unwrap().draft.text.clone()), "@flywheel ");
        // The next scheduled refresh (every five seconds) reads the nav again and keeps the draft.
        let navs = |fake: &Fake| fake.asked().iter().filter(|u| u.ends_with("/api/nav")).count();
        let before = navs(&fake);
        fake.fail_reads("/api/nav", None);
        rt.frame(5.5);
        until(&mut rt, |st| shown(st).is_some_and(|t| t.nav.is_some()));
        assert!(navs(&fake) > before, "no scheduled read of the nav");
        assert_eq!(read(&mut rt, |st| shown(st).unwrap().draft.text.clone()), "@flywheel ");
    }

    #[test]
    fn the_at_control_opens_the_list_on_the_mac_while_the_nav_is_missing() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_without_nav(&fake, MAC);
        rt.update(|st, _| mention::open(st, 10));
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "reply-choice-flywheel"));
    }

    #[test]
    fn a_nav_home_reads_after_the_thread_opened_reaches_it_even_when_home_was_not_ready() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened_without_nav(&fake, PHONE);
        fake.fail_reads("/api/nav", None);
        rt.update(|st, _| {
            home::tick_nav(st);
        });
        until(&mut rt, |st| shown(st).is_some_and(|t| t.nav.is_some()));
    }

    #[test]
    fn a_nav_that_names_no_role_keeps_the_roles_the_thread_had() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, 10);
        rt.update(|st, _| {
            let empty = Nav { roles: Default::default(), ..shown(st).unwrap().nav.clone().unwrap() };
            nav_landed(st, KEPT, &empty);
        });
        assert!(!read(&mut rt, |st| roles(shown(st).unwrap().nav.as_ref()).is_empty()));
    }

    fn kept_draft(rt: &mut Runtime<State>, id: u64) -> Option<String> {
        read(rt, move |st| st.prefs.get::<String>(&draft_key(KEPT, id)))
    }

    /// Replaces the draft of the thread shown, as typing would.
    fn set_draft(st: &mut State, words: &str) {
        let id = match st.top() {
            Screen::Thread(t) => t.id,
            _ => return,
        };
        if let Screen::Thread(t) = st.top_mut() {
            t.draft = TextEdit::new(words);
        }
        keep_draft(st, id);
    }

    fn shown(st: &State) -> Option<&Thread> {
        match st.top() {
            Screen::Thread(t) => Some(t),
            _ => None,
        }
    }

    /// A thread of `n` posts by two writers, a minute apart, ids 1 to `n`.
    fn long(n: u64) -> String {
        let posts: Vec<_> = (1..=n)
            .map(|i| {
                serde_json::json!({
                    "id": i, "at": 1_796_209_800_000_i64 + i as i64 * 60_000,
                    "sender": if i % 2 == 0 { "design" } else { "surveyor" },
                    "kind": "reply", "text": format!("Post {i}"),
                })
            })
            .collect();
        serde_json::json!({"id": 500, "title": "A long thread", "state": "open",
            "members": ["design", "surveyor"], "posts": posts})
        .to_string()
    }

    fn at_bottom(rt: &Runtime<State>) -> bool {
        rt.scroll_at_bottom("thread-posts") == Some(true)
    }

    /// Wheels the posts up by `dy` points.
    fn wheel_up(rt: &mut Runtime<State>, dy: f32) {
        let [x, y, w, h] = rect(rt, "thread-posts");
        rt.wheel(x + w / 2.0, y + h / 2.0, dy);
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn type_reply(rt: &mut Runtime<State>, words: &str) {
        crate::ui_tests::tap(rt, "reply");
        rt.frame(1.0 / 60.0);
        for c in words.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    #[test]
    fn thread_10_draws_markdown_day_lines_groups_and_ticks_at_390_1200_and_1000() {
        for (size, name) in [(PHONE, "thread-390"), (WIDE, "thread-1200"), ((1000.0, 800.0), "thread-1000")] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, 10);
            let words = texts(&rt);
            assert!(words.contains(&"#identities".to_owned()), "the place: {words:?}");
            assert!(words.iter().any(|w| w.starts_with("Thu 2 Dec") || w.contains("Dec 2026")), "a day line: {words:?}");
            assert!(has(&rt, "day-10") && !has(&rt, "day-12"), "one day, one line");
            assert!(has(&rt, "tick-10") && has(&rt, "tick-13"), "the owner's posts carry ticks");
            assert!(!has(&rt, "tick-12"), "a role's post has none");
            // The table and the code line scroll inside the post: the post is no wider than
            // the column it sits in.
            let column = rect(&rt, "thread-posts");
            let body = rect(&rt, "body-14");
            assert!(body[0] >= column[0] && body[0] + body[2] <= column[0] + column[2] + 0.5);
            compare(&mut rt, name);
        }
    }

    #[test]
    fn a_wide_table_and_a_long_code_line_scroll_sideways_inside_the_post() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        let column = rect(&rt, "thread-posts");
        let at = |rt: &Runtime<State>, part: &str| {
            crate::ui_tests::on_screen(rt)
                .into_iter()
                .filter(|e| !e.exiting)
                .find(|e| e.text.as_deref().is_some_and(|t| t.contains(part)))
                .unwrap_or_else(|| panic!("no text with {part}"))
                .rect
        };
        let right = column[0] + column[2];
        // The last table column starts outside the column, and the end of the code line is
        // outside it.
        for part in ["Why it matters to the change", "yard decision record"] {
            // The question card under it is tall: scroll the part into sight first.
            for _ in 0..20 {
                let r = at(&rt, part);
                if r[1] >= column[1] + 20.0 {
                    break;
                }
                rt.wheel_xy(column[0] + 60.0, column[1] + 100.0, 0.0, 200.0);
                for _ in 0..20 {
                    rt.frame(1.0 / 60.0);
                }
            }
            let before = at(&rt, part);
            assert!(before[0] + before[2] > right, "{part} is wider: {before:?}");
            let y = before[1] + before[3] / 2.0;
            let x = column[0] + 60.0;
            for _ in 0..4 {
                rt.wheel_xy(x, y, -200.0, 0.0);
                for _ in 0..20 {
                    rt.frame(1.0 / 60.0);
                }
            }
            let after = at(&rt, part);
            assert!(after[0] < before[0] - 100.0, "{part} moved left: {before:?} then {after:?}");
            if part.starts_with("Why") {
                assert!(before[0] >= right, "the column starts out of sight");
                assert!(after[0] < right - 20.0, "the column shows: {after:?}");
            } else {
                assert!(after[0] + after[2] <= right + 0.5, "the end of the line shows: {after:?}");
            }
            // The post, and the thread, did not move with it.
            assert_eq!(rect(&rt, "thread-posts"), column);
        }
    }

    #[test]
    fn a_role_post_is_drawn_in_full() {
        let fake = Arc::new(Fake::console());
        let rt = opened(&fake, PHONE, 10);
        let words = texts(&rt).join("\n");
        assert!(words.contains("A direct write to the record would be refused by the permission rules."));
    }

    #[test]
    fn the_newest_hundred_show_and_reaching_the_top_reveals_a_hundred_more_in_place() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/500", long(250));
        let mut rt = opened(&fake, PHONE, 500);
        assert!(has(&rt, "post-250") && has(&rt, "post-151") && !has(&rt, "post-150"));
        assert!(at_bottom(&rt), "it opens at the newest post");
        // Up to the top of the window.
        // Up to the top of the window, in one long throw.
        wheel_up(&mut rt, 100_000.0);
        assert!(has(&rt, "post-51") && !has(&rt, "post-50"), "a hundred more");
        // The post that was at the top stays on screen.
        let held = rect(&rt, "post-151");
        let view = rect(&rt, "thread-posts");
        assert!(held[1] >= view[1] - 1.0 && held[1] < view[1] + view[3], "{held:?} in {view:?}");
        // A refresh keeps the window.
        rt.update(|st, _| refresh(st, 500));
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
        assert!(has(&rt, "post-51") && !has(&rt, "post-50"));
        // Reaching the top again shows the rest.
        wheel_up(&mut rt, 100_000.0);
        assert!(has(&rt, "post-1"));
    }

    #[test]
    fn older_posts_are_reached_when_the_newest_hundred_fit_the_view() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/500", long(130));
        // Tall enough for a hundred posts and more: nothing scrolls.
        let mut rt = opened(&fake, (390.0, 12_000.0), 500);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        assert!(has(&rt, "post-130") && has(&rt, "post-31"));
        assert!(has(&rt, "post-1"), "the view is at the top, so the rest is shown");
    }

    #[test]
    fn a_read_that_lands_after_the_thread_was_closed_and_opened_again_changes_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        let stale: client::Thread = serde_json::from_str(&long(3)).unwrap();
        let old = read(&mut rt, |st| (shown(st).unwrap().uid, shown(st).unwrap().seq));
        rt.update(move |st, tx| {
            crate::ui::back(st);
            open(st, KEPT.into(), 10, "Again".into());
            // The first screen's read, answered late: its number is the new screen's first.
            landed(st, 10, old, Some(stale), tx);
            let t = find(st, 10).unwrap();
            assert!(!matches!(&t.read, Read::Ready(th) if th.id == 500), "stale posts replaced the new screen's");
        });
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && matches!(t.read, Read::Ready(_))));
        assert!(has(&rt, "post-18"));
    }

    #[test]
    fn a_thread_opened_again_while_the_last_slides_out_reads() {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        // Slides, as they do in the app.
        rt.update(|st, _| {
            st.nav = rune_kit::NavigationStackState::new(0).with_transition_duration(0.3);
        });
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        rt.frame(0.5);
        rt.update(|st, _| {
            crate::ui::back(st);
            open(st, KEPT.into(), 10, "Again".into());
            let threads = st.screens.iter().filter(|(_, s)| matches!(s, Screen::Thread(_))).count();
            assert_eq!(threads, 2, "the one sliding out is still held");
        });
        // Within the first few seconds: the schedule's own read comes at five, and is not it.
        let mut frames = 0;
        while !read(&mut rt, |st| shown(st).is_some_and(|t| matches!(t.read, Read::Ready(_)))) {
            frames += 1;
            assert!(frames < 200, "the screen opened last never read");
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn an_open_thread_reads_every_five_seconds() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        let reads = |fake: &Fake| fake.asked().iter().filter(|u| u.ends_with("/api/topics/10")).count();
        let before = reads(&fake);
        rt.frame(2.0);
        rt.frame(2.0);
        assert_eq!(reads(&fake), before, "not before five seconds");
        rt.frame(1.5);
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        assert_eq!(reads(&fake), before + 1);
    }

    #[test]
    fn a_covered_thread_makes_no_requests() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        rt.update(|st, _| super::super::push(st, Screen::Stub(super::super::stub::Stub::new("Over"))));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let reads = |fake: &Fake| fake.asked().iter().filter(|u| u.ends_with("/api/topics/10")).count();
        // A read is counted in `seq` the moment it is asked for, so no wait is needed.
        let seq = |rt: &mut Runtime<State>| {
            let mut n = 0;
            rt.update(|st, _| {
                n = st.screens.iter().map(|(_, s)| s).filter_map(|s| if let Screen::Thread(t) = s { Some(t.seq) } else { None }).sum::<u64>()
            });
            n
        };
        let (before, asked) = (seq(&mut rt), reads(&fake));
        for _ in 0..4 {
            rt.frame(2.0);
        }
        assert_eq!(seq(&mut rt), before, "a covered thread asked for a read");
        assert_eq!(reads(&fake), asked, "a covered thread reads again");
        // Back on top: one read at once, then the five-second schedule again.
        rt.update(|st, _| {
            super::super::back(st);
        });
        rt.frame(0.1);
        assert_eq!(seq(&mut rt), before + 1, "no read at once on return");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        assert_eq!(reads(&fake), asked + 1);
        rt.frame(4.0);
        assert_eq!(seq(&mut rt), before + 1, "polled before five seconds");
        rt.frame(1.5);
        assert_eq!(seq(&mut rt), before + 2, "no periodic read after return");
    }

    #[test]
    fn a_thread_covered_with_a_read_out_reads_again_when_it_lands_on_top() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        rt.update(|st, _| {
            super::super::push(st, Screen::Stub(super::super::stub::Stub::new("Over")));
            if let Some(Screen::Thread(t)) = st.screens.iter_mut().map(|(_, s)| s).find(|s| matches!(s, Screen::Thread(_))) {
                t.reading = true;
            }
        });
        rt.frame(0.1);
        rt.update(|st, _| {
            super::super::back(st);
        });
        let mut seq = 0;
        rt.update(|st, _| {
            if let Screen::Thread(t) = st.top() {
                seq = t.seq;
            }
        });
        rt.frame(0.1);
        rt.update(|st, _| {
            if let Screen::Thread(t) = st.top_mut() {
                assert_eq!(t.seq, seq, "read while one was out");
                t.reading = false;
            }
        });
        rt.frame(0.1);
        rt.update(|st, _| {
            if let Screen::Thread(t) = st.top() {
                assert_eq!(t.seq, seq + 1, "no catch-up read after it landed");
            }
        });
    }

    #[test]
    fn the_view_follows_new_posts_and_reading_back_keeps_the_place() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/500", long(40));
        let mut rt = opened(&fake, PHONE, 500);
        assert!(at_bottom(&rt));
        // A new post while at the bottom: the view goes with it.
        fake.serve("/api/topics/500", long(41));
        rt.update(|st, _| refresh(st, 500));
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(has(&rt, "post-41") && at_bottom(&rt));
        // Reading back: a new post leaves the place and offers "New messages".
        wheel_up(&mut rt, 600.0);
        assert!(!at_bottom(&rt));
        let before = rect(&rt, "post-20");
        fake.serve("/api/topics/500", long(42));
        rt.update(|st, _| refresh(st, 500));
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
        rt.frame(1.0 / 60.0);
        assert_eq!(rect(&rt, "post-20")[1], before[1]);
        assert!(has(&rt, "new-messages"));
        crate::ui_tests::tap(&mut rt, "new-messages");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert!(at_bottom(&rt) && !has(&rt, "new-messages"));
    }

    #[test]
    fn send_writes_the_reply_and_clears_the_draft() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        let mut rt = opened(&fake, PHONE, 10);
        type_reply(&mut rt, "Yes");
        assert!(has(&rt, "send"));
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.sending && t.draft.text.is_empty()));
        let written = fake.written();
        let replies: Vec<_> = written.iter().filter(|w| w.1.ends_with("/api/topics/10/reply")).collect();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].0, Method::Json);
        assert_eq!(kept_draft(&mut rt, 10), None);
    }

    #[test]
    fn command_r_quotes_the_last_post_and_the_reply_carries_it() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        let mut rt = opened(&fake, PHONE, 10);
        let last = read(&mut rt, |st| match shown(st).map(|t| &t.read) {
            Some(Read::Ready(th)) => th.posts.iter().rev().find(|p| p.kind != "event").map(|p| p.id),
            _ => None,
        })
        .expect("a post to quote");
        assert!(!has(&rt, "quoting"));
        rt.update(quote_last);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "quoting"), "the box shows what it answers");
        assert_eq!(read(&mut rt, |st| shown(st).and_then(|t| t.quoting)), Some(last));
        type_reply(&mut rt, "Yes");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.sending && t.draft.text.is_empty()));
        assert_eq!(writes(&fake, 10, "reply")[0]["reply_to"], last);
        assert_eq!(read(&mut rt, |st| shown(st).and_then(|t| t.quoting)), None, "sent: no longer quoted");
        // Clear drops the quote and the reply answers the thread.
        rt.update(quote_last);
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "quoting-clear");
        assert_eq!(read(&mut rt, |st| shown(st).and_then(|t| t.quoting)), None);
    }

    #[test]
    fn words_typed_while_a_reply_is_going_are_not_lost_when_it_is_taken() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        rt.update(|st, _| {
            set_draft(st, "A");
            send(st, 10);
            // The owner goes on typing before the console answers.
            set_draft(st, "AB");
        });
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.sending));
        assert_eq!(writes(&fake, 10, "reply").len(), 1);
        assert_eq!(draft_text(&mut rt), "AB");
        assert_eq!(kept_draft(&mut rt, 10).as_deref(), Some("AB"));
    }

    #[test]
    fn a_reply_taken_after_the_owner_left_forgets_the_kept_draft() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        rt.update(|st, _| {
            set_draft(st, "On its way");
            send(st, 10);
            crate::ui::back(st);
        });
        until(&mut rt, |st| st.prefs.get::<String>(&draft_key(KEPT, 10)).is_none());
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        assert_eq!(draft_text(&mut rt), "");
        assert_eq!(writes(&fake, 10, "reply").len(), 1);
    }

    /// The thread 10 fixture with the owner's post `words` at `at` added.
    fn with_owner_post(words: &str, at: i64) -> String {
        let mut body: serde_json::Value = serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
        body["posts"].as_array_mut().unwrap().push(serde_json::json!({
            "id": 99, "at": at, "sender": "owner", "kind": "reply", "text": words,
        }));
        body.to_string()
    }

    #[test]
    fn a_reply_with_no_answer_that_yardd_stored_is_read_back_and_not_sent_again() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        fake.lose_writes(true);
        fake.after_write("POST /api/topics/10/reply", "/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        type_reply(&mut rt, "Yes");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.is_none()));
        assert_eq!(draft_text(&mut rt), "", "the post is there: the draft is done with");
        assert!(has(&rt, "post-99"));
        assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
    }

    #[test]
    fn a_reply_with_no_answer_that_never_arrived_keeps_the_draft_under_a_line_and_sends_again_on_a_press() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        fake.lose_writes(false);
        type_reply(&mut rt, "Yes");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing))
        });
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert_eq!(draft_text(&mut rt), "Yes");
        assert!(read(&mut rt, |st| !shown(st).unwrap().checking()), "Send is offered");
        fake.answer_writes(200, r#"{"ok":true}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.draft.text.is_empty()));
        assert_eq!(writes(&fake, 10, "reply").len(), 1);
    }

    #[test]
    fn a_read_back_that_fails_keeps_send_off_and_the_next_read_tries_again() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        fake.lose_writes(true);
        type_reply(&mut rt, "Yes");
        // No read can be made either.
        fake.serve("/api/topics/10", "not json");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Failed))
        });
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert!(read(&mut rt, |st| shown(st).unwrap().checking()), "Send stays off");
        // The thread reads again, and holds the post.
        fake.serve("/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        rt.update(|st, _| refresh(st, 10));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.unsure.is_none()));
        assert_eq!(draft_text(&mut rt), "");
    }

    #[test]
    fn a_reply_yardd_took_whose_answer_was_lost_is_not_posted_again_by_a_press_before_the_read_back_finds_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        fake.lose_writes(true);
        type_reply(&mut rt, "Yes");
        // The thread cannot be read yet, so the read-back has not seen the post.
        fake.serve("/api/topics/10", "not json");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Failed))
        });
        rt.frame(1.0 / 60.0);
        for _ in 0..2 {
            crate::ui_tests::tap(&mut rt, "send");
            rt.frame(1.0 / 60.0);
        }
        rt.update(|st, _| send(st, 10));
        assert!(!read(&mut rt, |st| shown(st).unwrap().sending), "a press does nothing");
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "no second post");
        assert_eq!(draft_text(&mut rt), "Yes");
        // The read-back reads the thread and finds the post.
        fake.serve("/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        rt.update(|st, _| refresh(st, 10));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.unsure.is_none()));
        assert_eq!(draft_text(&mut rt), "");
        assert!(has(&rt, "post-99"));
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "still one post");
    }

    #[test]
    fn a_reply_lost_after_the_owner_left_is_still_held_until_a_read_back_finds_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        fake.lose_writes(true);
        fake.after_write("POST /api/topics/10/reply", "/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        rt.update(|st, _| {
            set_draft(st, "Yes");
            send(st, 10);
            crate::ui::back(st);
        });
        // The answer is lost with no thread open to hear it.
        until(&mut rt, |st| crate::prefs::get::<Unsure>(&st.prefs, &unsure_key(KEPT, 10)).is_some());
        assert_eq!(kept_draft(&mut rt, 10).as_deref(), Some("Yes"));
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        assert!(read(&mut rt, |st| shown(st).unwrap().checking()), "Send is held on reopening");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.unsure.is_none()));
        assert_eq!(draft_text(&mut rt), "", "the post is there: the draft is done with");
        assert_eq!(kept_draft(&mut rt, 10), None);
        assert_eq!(writes(&fake, 10, "reply").len(), 1);
    }

    /// Sends "Yes" from thread 10 and opens the thread again before the send's answer can
    /// arrive: the answer lands on a later frame than this update.
    fn send_and_reopen(rt: &mut Runtime<State>) {
        rt.update(|st, _| {
            set_draft(st, "Yes");
            send(st, 10);
            crate::ui::back(st);
            open(st, KEPT.into(), 10, "Again".into());
            let t = find(st, 10).unwrap();
            assert!(t.sending && t.unsure.is_some(), "the reopened screen starts with Send held");
            // A press on the reopened screen before the answer posts nothing.
            send(st, 10);
        });
    }

    /// Whether the thread shown holds Send, as its button does.
    fn send_disabled(rt: &mut Runtime<State>) -> bool {
        read(rt, |st| shown(st).is_some_and(|t| t.sending || t.checking()))
    }

    #[test]
    fn a_screen_reopened_before_a_lost_answer_of_a_reply_yardd_stored_holds_send_and_finds_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        fake.lose_writes(true);
        fake.after_write("POST /api/topics/10/reply", "/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        send_and_reopen(&mut rt);
        rt.frame(1.0 / 60.0);
        assert!(send_disabled(&mut rt), "Send is held");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.is_none()));
        assert!(has(&rt, "post-99"), "the read-back found the post");
        assert_eq!(draft_text(&mut rt), "");
        assert!(read(&mut rt, |st| crate::prefs::get::<Unsure>(&st.prefs, &unsure_key(KEPT, 10)).is_none()), "the kept send is settled");
        rt.update(|st, _| send(st, 10));
        rt.frame(1.0 / 60.0);
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "a second press posts nothing");
    }

    #[test]
    fn a_screen_reopened_before_a_lost_answer_of_a_reply_yardd_lost_offers_send_again_with_the_draft() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        fake.lose_writes(false);
        send_and_reopen(&mut rt);
        rt.frame(1.0 / 60.0);
        assert!(send_disabled(&mut rt), "Send is held");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing))
        });
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert_eq!(draft_text(&mut rt), "Yes");
        assert!(!send_disabled(&mut rt), "Send is offered again");
        fake.answer_writes(200, r#"{"ok":true}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.draft.text.is_empty()));
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "the retry posts once");
    }

    #[test]
    fn a_failed_settings_write_shows_one_line_and_a_send_still_goes_out() {
        let dir = std::env::temp_dir().join(format!("t605-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        // A settings file under a regular file: every write to it fails, the value stays in memory.
        let mut prefs = rune::prefs::Prefs::at(blocker.join("prefs.json"));
        assert!(prefs.set("origin", KEPT).is_err());
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        rt.update(|st, _| {
            set_draft(st, "Yes");
            send(st, 10);
        });
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && !t.sending));
        rt.frame(1.0 / 60.0);
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "the send goes out");
        assert!(
            texts(&rt).contains(&"Could not save to this device: drafts are not kept if the app quits.".to_owned()),
            "the failed write is shown"
        );
    }

    #[test]
    fn with_settings_that_cannot_be_saved_a_send_still_reads_back_and_the_line_goes_after_a_saved_write() {
        let dir = std::env::temp_dir().join(format!("t605-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let blocker = dir.join("not-a-dir");
        std::fs::write(&blocker, b"x").unwrap();
        let mut prefs = rune::prefs::Prefs::at(blocker.join("prefs.json"));
        assert!(prefs.set("origin", KEPT).is_err());
        let line = "Could not save to this device: drafts are not kept if the app quits.".to_owned();
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        // A reply the console stored without answering is read back from memory, not sent again.
        fake.lose_writes(true);
        fake.after_write("POST /api/topics/10/reply", "/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        rt.update(|st, _| {
            set_draft(st, "Yes");
            send(st, 10);
        });
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.is_none()));
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
        // One that never arrived says so.
        fake.lose_writes(false);
        rt.update(|st, _| {
            set_draft(st, "Again");
            send(st, 10);
        });
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing))
        });
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert!(texts(&rt).contains(&line), "the failed write is shown");
        // The settings can be saved again: the next write clears the line.
        std::fs::remove_file(&blocker).unwrap();
        rt.update(|st, _| set_draft(st, "Saved"));
        rt.frame(1.0 / 60.0);
        assert!(!texts(&rt).contains(&line), "a saved write clears the line");
        let _ = std::fs::remove_dir_all(&dir);
    }

    const SAVE_LINE: &str = "Could not save to this device: drafts are not kept if the app quits.";

    /// Settings that save now: thread 10 open over them. `break_saves` makes every later write fail
    /// and `mend_saves` makes them work again, so a test can fail one write on its own.
    fn savable(tag: &str) -> (Arc<Fake>, Runtime<State>, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("t605-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let file = root.join("p").join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        (fake, rt, file)
    }

    /// A folder where the settings file was: every write of the settings fails, while the folder
    /// beside it, where attached files are copied, still works.
    fn break_saves(file: &std::path::Path) {
        let _ = std::fs::remove_file(file);
        std::fs::create_dir(file).unwrap();
    }

    fn mend_saves(file: &std::path::Path) {
        std::fs::remove_dir(file).unwrap();
    }

    fn unsaved(rt: &mut Runtime<State>) -> bool {
        read(rt, |st| st.unsaved)
    }

    /// Sets the draft with no write to the settings, so the write under test is the first.
    fn draft_unkept(st: &mut State, words: &str) {
        if let Screen::Thread(t) = st.top_mut() {
            t.draft = TextEdit::new(words);
        }
    }

    #[test]
    fn a_failed_write_of_the_pending_send_alone_shows_the_line_and_a_saved_write_clears_it() {
        let (fake, mut rt, file) = savable("pending");
        assert!(!unsaved(&mut rt));
        break_saves(&file);
        let mut at_send = false;
        rt.update(|st, _| {
            draft_unkept(st, "Yes");
            send(st, 10);
            at_send = st.unsaved;
        });
        assert!(at_send, "the record of the send could not be saved");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && !t.sending));
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "the send went out");
        assert!(texts(&rt).contains(&SAVE_LINE.to_owned()));
        mend_saves(&file);
        rt.update(|st, _| set_draft(st, "Saved"));
        rt.frame(1.0 / 60.0);
        assert!(!unsaved(&mut rt));
        assert!(!texts(&rt).contains(&SAVE_LINE.to_owned()), "a saved write clears the line");
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_failed_write_of_an_unsure_option_answer_alone_shows_the_line_and_a_saved_write_clears_it() {
        let (_fake, mut rt, file) = savable("answers");
        break_saves(&file);
        let sent = cards::Submitted { draft: "Note".into(), note: "Note".into(), files: Vec::new(), at: 0 };
        rt.update(|st, _| cards::unsure(st, 10, 18, sent));
        assert!(unsaved(&mut rt), "the answer that got no reply could not be saved");
        mend_saves(&file);
        rt.update(|st, _| keep_unsure_answers(st, 10));
        assert!(!unsaved(&mut rt), "a saved write clears the line");
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_failed_removal_of_a_kept_draft_alone_shows_the_line_and_a_saved_write_clears_it() {
        let (_fake, mut rt, file) = savable("removal");
        rt.update(|st, _| set_draft(st, "Kept"));
        assert!(!unsaved(&mut rt), "the draft was saved");
        break_saves(&file);
        rt.update(|st, _| set_draft(st, ""));
        assert!(unsaved(&mut rt), "the kept draft could not be removed");
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&SAVE_LINE.to_owned()));
        mend_saves(&file);
        rt.update(|st, _| set_draft(st, "Again"));
        assert!(!unsaved(&mut rt), "a saved write clears the line");
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_failed_write_of_the_files_attached_to_a_reply_alone_shows_the_line_and_a_saved_write_clears_it() {
        let (_fake, mut rt, file) = savable("files");
        break_saves(&file);
        paste_image(&mut rt);
        assert!(has(&rt, "chip-0"), "the file is attached for this run");
        assert!(unsaved(&mut rt), "the list of files could not be saved");
        assert!(texts(&rt).contains(&SAVE_LINE.to_owned()));
        mend_saves(&file);
        paste_image(&mut rt);
        assert!(!unsaved(&mut rt), "a saved write clears the line");
        assert!(!texts(&rt).contains(&SAVE_LINE.to_owned()));
        let _ = std::fs::remove_dir_all(file.parent().unwrap().parent().unwrap());
    }

    /// Sends "Yes" from thread 10 with the settings in `file`, then drops the app before the
    /// answer lands and opens thread 10 in a new one loaded from the same settings.
    fn send_and_relaunch(fake: &Arc<Fake>, file: &std::path::Path) -> Runtime<State> {
        let mut prefs = rune::prefs::Prefs::at(file);
        prefs.set("origin", KEPT).unwrap();
        let mut rt = runtime(fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        rt.update(|st, _| {
            set_draft(st, "Yes");
            send(st, 10);
        });
        drop(rt);
        // The request the old app made reaches the console, or is lost, after it is gone.
        let sent = fake.wait_for_writes(1, std::time::Duration::from_secs(30));
        assert!(sent, "the reply never reached the fake console");
        let mut rt = runtime(fake, rune::prefs::Prefs::at(file), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        // The reopened thread's read runs on a worker: held back, it cannot land (and settle the
        // send) before the hold is looked at.
        fake.hold_reads("/api/topics/10");
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| shown(st).unwrap().checking()), "Send is held after the restart");
        assert!(send_disabled(&mut rt));
        fake.release_reads();
        rt
    }

    fn write_to(fake: &Fake) {
        use crate::client::Fetch;
        let _ = fake.send_with(Method::Json, "http://h/api/topics/10/reply", b"{}", &[]);
    }

    /// t-604: with no write sent, the wait fails: it does not pass on its own.
    #[test]
    fn wait_for_writes_fails_when_no_write_is_sent() {
        let fake = Fake::console();
        assert!(!fake.wait_for_writes(1, std::time::Duration::from_millis(20)));
        write_to(&fake);
        assert!(!fake.wait_for_writes(2, std::time::Duration::from_millis(20)), "one write is not two");
    }

    /// t-604: a write held back keeps the wait blocked until it reaches the fake, and a lost
    /// write counts, though the fake never records it.
    #[test]
    fn wait_for_writes_blocks_until_the_write_reaches_the_fake() {
        for stored in [true, false] {
            let fake = Arc::new(Fake::console());
            fake.lose_writes(stored);
            let (go, held) = std::sync::mpsc::channel::<()>();
            let sender = {
                let fake = Arc::clone(&fake);
                std::thread::spawn(move || {
                    held.recv().unwrap();
                    write_to(&fake);
                })
            };
            // The write is held back: nothing has reached the fake, so the wait cannot be met.
            assert!(!fake.wait_for_writes(1, std::time::Duration::from_millis(20)));
            go.send(()).unwrap();
            assert!(fake.wait_for_writes(1, std::time::Duration::from_secs(30)), "stored: {stored}");
            sender.join().unwrap();
            assert_eq!(fake.written().len(), usize::from(stored), "stored: {stored}");
        }
    }

    #[test]
    fn a_reply_sent_before_a_restart_is_held_and_read_back_both_ways() {
        let dir = std::env::temp_dir().join(format!("yard-thread-pending-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // yardd holds the post: the read-back finds it.
        let file = dir.join("held.json");
        let fake = Arc::new(Fake::console());
        fake.lose_writes(true);
        fake.serve("/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        let mut rt = send_and_relaunch(&fake, &file);
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.unsure.is_none()));
        assert_eq!(draft_text(&mut rt), "");
        rt.update(|st, _| send(st, 10));
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
        drop(rt);
        // yardd does not hold it: Send is offered again with the draft.
        let file = dir.join("lost.json");
        let fake = Arc::new(Fake::console());
        fake.lose_writes(false);
        let mut rt = send_and_relaunch(&fake, &file);
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing))
        });
        rt.frame(1.0 / 60.0);
        assert_eq!(draft_text(&mut rt), "Yes");
        assert!(!send_disabled(&mut rt), "Send is offered again");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The reopened thread's read may land before the first frame is drawn. The read is not held
    /// here: the test waits until the console has answered it (a condition, not a clock), then
    /// draws the frame. The hold goes either way.
    #[test]
    fn a_read_that_lands_before_the_first_frame_of_a_reopened_thread_drops_the_hold() {
        let dir = std::env::temp_dir().join(format!("yard-thread-race-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("race.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let unsure = Unsure {
            draft: "Yes".into(),
            words: "Yes".into(),
            files: Vec::new(),
            attached: 0,
            at: crate::ui_tests::NOW,
            send: 1,
            check: Check::Reading,
            read: None,
        };
        crate::prefs::set(&mut prefs, &unsure_key(KEPT, 10), &unsure).unwrap();
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/10", with_owner_post("Yes", crate::ui_tests::NOW + 1000));
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        let answered = |fake: &Fake| fake.answered().iter().filter(|u| u.ends_with("/api/topics/10")).count();
        let before = answered(&fake);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        // The worker has been answered: it queues the result at once, ahead of the frame.
        while answered(&fake) == before {
            std::thread::yield_now();
        }
        rt.frame(1.0 / 60.0);
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.unsure.is_none()));
        assert!(!send_disabled(&mut rt), "the read found the post: the hold is dropped");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_reply_with_files_sent_before_a_restart_is_found_by_its_file_count() {
        let dir = std::env::temp_dir().join(format!("yard-thread-pending-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("files.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        // What a send with one attached file saved when it started: no file ids yet.
        let unsure = Unsure {
            draft: "Yes".into(),
            words: "Yes".into(),
            files: Vec::new(),
            attached: 1,
            at: crate::ui_tests::NOW,
            send: 1,
            check: Check::Reading,
            read: None,
        };
        crate::prefs::set(&mut prefs, &unsure_key(KEPT, 10), &unsure).unwrap();
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/10", with_owner_files("Yes", Some(101)));
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle() && t.unsure.is_none()));
        assert!(writes(&fake, 10, "reply").is_empty(), "nothing is sent again");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn opening_a_thread_tells_yardd_the_newest_post_seen() {
        let fake = Arc::new(Fake::console());
        let _rt = opened(&fake, PHONE, 10);
        assert_eq!(writes(&fake, 10, "seen"), [serde_json::json!({"post": 18})]);
    }

    #[test]
    fn a_post_that_arrives_in_the_open_thread_is_told_too_and_one_off_screen_is_not() {
        let fake = Arc::new(Fake::console());
        fake.serve("/api/topics/500", long(40));
        let mut rt = opened(&fake, PHONE, 500);
        fake.serve("/api/topics/500", long(41));
        rt.update(|st, _| refresh(st, 500));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        assert_eq!(writes(&fake, 500, "seen"), [serde_json::json!({"post": 40}), serde_json::json!({"post": 41})]);
        // Reading back, a new post is not seen until the owner is at the foot again.
        wheel_up(&mut rt, 600.0);
        fake.serve("/api/topics/500", long(42));
        rt.update(|st, _| refresh(st, 500));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        assert_eq!(writes(&fake, 500, "seen").len(), 2);
        crate::ui_tests::tap(&mut rt, "new-messages");
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        assert_eq!(writes(&fake, 500, "seen").last(), Some(&serde_json::json!({"post": 42})));
    }

    #[test]
    fn a_draft_is_kept_across_a_relaunch() {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-thread-draft-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        type_reply(&mut rt, "Half a thought");
        drop(rt);
        let mut rt = runtime(&fake, rune::prefs::Prefs::at(&file), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        assert_eq!(draft_text(&mut rt), "Half a thought");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_refused_reply_says_why_and_keeps_the_draft() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(409, r#"{"ok":false,"error":"closed"}"#);
        let mut rt = opened(&fake, PHONE, 10);
        type_reply(&mut rt, "Yes");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.sending));
        assert!(has(&rt, "send-error"));
        assert_eq!(read(&mut rt, |st| shown(st).unwrap().draft.text.clone()), "Yes");
    }

    #[test]
    fn the_draft_is_kept_when_the_owner_leaves_the_thread() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        type_reply(&mut rt, "Half a thought");
        crate::ui_tests::tap(&mut rt, "back");
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| shown(st).is_none()));
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        rt.frame(1.0 / 60.0);
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().draft.text.clone()),
            "Half a thought"
        );
    }

    /// The reply's height with `n` lines in it, in a window of `size`.
    fn reply_height(size: (f32, f32), n: usize) -> f32 {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        rt.update(move |st, _| {
            if let Screen::Thread(t) = st.top_mut() {
                t.draft = TextEdit::new("line\n".repeat(n));
            }
        });
        (0..90).map(|_| rt.frame(1.0 / 60.0)).for_each(drop);
        rect(&rt, "reply")[3]
    }

    #[test]
    fn the_reply_box_grows_to_forty_percent_of_the_window_then_scrolls() {
        let (h, tall_h) = (MAC.1, 1400.0);
        let eight = reply_height(MAC, 8);
        let twenty = reply_height(MAC, 20);
        let sixty = reply_height(MAC, 60);
        // Past eight lines it still grows, to the share of the window's height and no further.
        assert!(twenty > eight + 20.0, "{eight} then {twenty}");
        assert!(sixty <= h * 0.4 + 0.5 && sixty > h * 0.4 - 20.0, "{sixty}");
        // A taller window lets it grow taller.
        let taller = reply_height((MAC.0, tall_h), 60);
        assert!(taller <= tall_h * 0.4 + 0.5 && taller > sixty + 100.0, "{taller}");
    }

    #[test]
    fn the_reply_box_sits_above_the_keyboard() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        rt.set_keyboard_inset(300.0);
        rt.frame(1.0 / 60.0);
        let [_, y, _, h] = rect(&rt, "reply");
        assert!(y + h <= PHONE.1 - 300.0, "{}", y + h);
    }

    #[test]
    fn a_long_post_shows_its_first_part_and_show_more() {
        let fake = Arc::new(Fake::console());
        let text = "A line of a long post.\n".repeat(150);
        let body = serde_json::json!({"id": 500, "title": "Long", "state": "open",
            "posts": [{"id": 1, "at": 1_796_209_800_000_i64, "sender": "design",
                "kind": "reply", "text": text}]});
        fake.serve("/api/topics/500", body.to_string());
        let mut rt = opened(&fake, PHONE, 500);
        assert!(texts(&rt).contains(&"Show more".to_owned()));
        crate::ui_tests::tap(&mut rt, "more-1");
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"Show less".to_owned()));
    }

    #[test]
    fn a_long_body_is_cut_at_a_line_end() {
        assert_eq!(cut("short"), None);
        let body = format!("{}\n{}", "a".repeat(1990), "b".repeat(100));
        assert_eq!(cut(&body), Some("a".repeat(1990).as_str()));
    }

    // Files on a reply (ticket 21; Amendment D-320-1).

    fn png(w: u32, h: u32) -> Vec<u8> {
        crate::pictures::tests::picture(w, h, false, ::image::ImageFormat::Png)
    }

    /// The text of the element keyed `key`.
    fn text_of(rt: &Runtime<State>, key: &str) -> Option<String> {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| !e.exiting && e.key.as_deref() == Some(key))
            .and_then(|e| e.text)
    }

    /// Pastes an image into the reply box.
    fn paste_image(rt: &mut Runtime<State>) {
        paste_png(rt, png(4, 4));
    }

    /// Pastes the PNG `bytes` into the reply box.
    fn paste_png(rt: &mut Runtime<State>, bytes: Vec<u8>) {
        crate::ui_tests::tap(rt, "reply");
        rt.frame(1.0 / 60.0);
        let image = rune::ClipboardImage::from_png(bytes).unwrap();
        rt.paste_content(rune::ClipboardContent::new("").with_image(image));
        rt.frame(1.0 / 60.0);
    }

    /// A file of `n` bytes in a folder of its own, named `name`.
    fn on_disk(tag: &str, name: &str, n: usize) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-attach-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, vec![7_u8; n]).unwrap();
        path
    }

    fn files_sent(fake: &Fake) -> Vec<serde_json::Value> {
        writes(fake, 10, "reply").into_iter().map(|w| w["files"].clone()).collect()
    }

    fn sent_back(st: &State) -> bool {
        shown(st).is_some_and(|t| t.idle() && !t.sending)
    }

    #[test]
    fn pasted_images_are_named_in_turn_and_upload_only_on_send_before_the_reply() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        paste_image(&mut rt);
        paste_image(&mut rt);
        assert_eq!(attach::thumb::named(&rt, 0).as_deref(), Some("Image, pasted-1.png"));
        assert_eq!(attach::thumb::named(&rt, 1).as_deref(), Some("Image, pasted-2.png"));
        assert!(fake.uploads().is_empty(), "nothing goes until Send");
        assert!(writes(&fake, 10, "reply").is_empty());
        type_reply(&mut rt, "See");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, sent_back);
        let names: Vec<_> = fake.uploads().into_iter().map(|(url, name, _)| (url, name)).collect();
        let url = format!("{KEPT}/api/files");
        assert_eq!(names, [(url.clone(), "pasted-1.png".to_owned()), (url, "pasted-2.png".to_owned())]);
        assert_eq!(writes(&fake, 10, "reply")[0]["text"], "See");
        assert_eq!(files_sent(&fake), [serde_json::json!([101, 102])], "one post, once");
        assert!(!has(&rt, "chip-0"), "the files leave the draft once sent");
        assert_eq!(read(&mut rt, |st| crate::prefs::get::<serde_json::Value>(&st.prefs, &attach::key(&draft_key(KEPT, 10)))), None);
    }

    #[test]
    fn a_reply_of_files_alone_sends_with_blank_text() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        paste_image(&mut rt);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, sent_back);
        assert_eq!(writes(&fake, 10, "reply")[0]["text"], "");
        assert_eq!(files_sent(&fake), [serde_json::json!([101])]);
    }

    #[test]
    fn a_picked_file_shows_its_upload_s_progress_on_its_chip() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        crate::ui::phone_box::tests::pick_file(&mut rt);
        assert!(rt.file_dialog().is_some(), "the picker is up");
        let path = on_disk("progress", "plan.pdf", 1000);
        rt.resolve_file_dialog_files(Some(vec![path.clone()])).unwrap();
        rt.frame(1.0 / 60.0);
        assert_eq!(text_of(&rt, "chip-name-0").as_deref(), Some("plan.pdf"));
        assert_eq!(text_of(&rt, "chip-status-0").as_deref(), Some("1.0 KB"));
        fake.hold_uploads();
        crate::ui_tests::tap(&mut rt, "send");
        // The fake holds the upload half sent: block until it says so, then one frame draws it.
        fake.wait_for_half_sent();
        rt.frame(1.0 / 60.0);
        assert_eq!(read(&mut rt, |st| shown(st).unwrap().files[0].up()), attach::Up::Going(500));
        assert_eq!(text_of(&rt, "chip-status-0").as_deref(), Some("Uploading 50%"));
        assert!(writes(&fake, 10, "reply").is_empty(), "the post waits for its files");
        fake.release_uploads();
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn an_answer_carries_the_files_attached_in_the_reply_box() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        paste_image(&mut rt);
        crate::ui_tests::tap(&mut rt, "pick-18-A");
        rt.frame(1.0 / 60.0);
        // The note is the card's own (t-1166); the files still come from the reply box.
        crate::ui_tests::tap(&mut rt, "add-note-18");
        rt.frame(1.0 / 60.0);
        for c in "See the picture".chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        crate::ui_tests::tap(&mut rt, "send-answer-18");
        until(&mut rt, sent_back);
        let answers: Vec<serde_json::Value> = fake
            .written()
            .into_iter()
            .filter(|(_, url, _)| url.ends_with("/api/questions/18/answer"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect();
        assert_eq!(
            answers,
            [serde_json::json!({"option": "A", "text": "See the picture", "files": [101]})]
        );
        assert!(writes(&fake, 10, "reply").is_empty(), "no plain reply went with it");
        assert_eq!(fake.uploads().len(), 1);
    }

    #[test]
    fn a_failed_upload_keeps_the_post_unsent_and_its_chip_offers_retry() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        paste_image(&mut rt);
        type_reply(&mut rt, "See");
        fake.answer_uploads(Some((413, r#"{"error":"size"}"#)));
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, sent_back);
        assert_eq!(
            text_of(&rt, "chip-status-0").as_deref(),
            Some("Not sent: this file is too large for Yard")
        );
        assert!(has(&rt, "chip-retry-0"));
        assert!(writes(&fake, 10, "reply").is_empty(), "no post without its files");
        assert_eq!(draft_text(&mut rt), "See");
        fake.answer_uploads(None);
        crate::ui_tests::tap(&mut rt, "chip-retry-0");
        until(&mut rt, |st| sent_back(st) && shown(st).is_some_and(|t| t.draft.text.is_empty()));
        assert_eq!(fake.uploads().len(), 2, "the failed upload and its retry");
        assert_eq!(files_sent(&fake), [serde_json::json!([102])]);
    }

    #[test]
    fn a_draft_s_files_are_kept_on_the_device_and_sent_after_a_relaunch_a_day_later() {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-thread-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        paste_image(&mut rt);
        type_reply(&mut rt, "Later");
        drop(rt);
        let copies: Vec<_> = std::fs::read_dir(dir.join("attached")).unwrap().collect();
        assert_eq!(copies.len(), 1, "a copy is kept beside the settings");
        let mut rt = crate::ui_tests::runtime_on(&fake, rune::prefs::Prefs::at(&file), PHONE, || {
            crate::ui_tests::NOW + crate::ui_tests::DAY
        });
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        assert_eq!(draft_text(&mut rt), "Later");
        assert_eq!(attach::thumb::named(&rt, 0).as_deref(), Some("Image, pasted-1.png"));
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| sent_back(st) && shown(st).is_some_and(|t| t.files.is_empty()));
        assert_eq!(fake.uploads()[0].2, png(4, 4), "the copy on the device is what goes");
        assert_eq!(files_sent(&fake), [serde_json::json!([101])]);
        assert_eq!(std::fs::read_dir(dir.join("attached")).unwrap().count(), 0, "and it is gone once sent");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Whether the `i`th file of the open thread's draft has its thumbnail decoded.
    fn thumb_ready(st: &State, i: usize) -> bool {
        shown(st).and_then(|t| t.files.get(i)).is_some_and(|a| matches!(attach::thumb::of(a), attach::thumb::Thumb::Ready(_)))
    }

    /// Whether the `i`th file of the open thread's draft is known not to decode.
    fn thumb_not(st: &State, i: usize) -> bool {
        shown(st).and_then(|t| t.files.get(i)).is_some_and(|a| matches!(attach::thumb::of(a), attach::thumb::Thumb::Not))
    }

    /// The colours drawn in the `i`th chip's thumbnail: `bg=… ink=…`.
    fn thumb_colours(rt: &mut Runtime<State>, i: usize) -> String {
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let screen = rect(rt, "kit-root");
        let at = rect(rt, &format!("chip-thumb-{i}"));
        // Inside its border and clear of its rounded corners.
        let at = [at[0] + 6.0, at[1] + 6.0, at[2] - 12.0, at[3] - 12.0];
        let (w, h, rgba) = rt.capture_subtree_pixels("kit-root").unwrap().to_rgba().unwrap();
        crate::ui_tests::colours(w, h, &rgba, w as f32 / screen[2], at)
    }

    /// The tooltip of the element keyed `key`.
    fn help_of(rt: &Runtime<State>, key: &str) -> Option<String> {
        crate::ui_tests::on_screen(rt).into_iter().find(|e| !e.exiting && e.key.as_deref() == Some(key)).and_then(|e| e.help)
    }

    /// The pasted 4 by 4 image, `png(4, 4)`, as `colours` reads it: dark blue throughout.
    const PASTED_INK: &str = "bg=#000080";

    #[test]
    fn a_pasted_image_draws_a_thumbnail_a_pdf_its_name_and_a_restored_draft_the_thumbnail_again() {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-thread-thumbs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let start = |prefs| {
            let mut rt = runtime(&fake, prefs, PHONE);
            rt.update(|st, _| home::refresh(st));
            until(&mut rt, home_settled);
            rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
            until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
            rt
        };
        let mut rt = start(prefs);
        paste_image(&mut rt);
        until(&mut rt, |st| thumb_ready(st, 0));
        assert_eq!(attach::thumb::named(&rt, 0).as_deref(), Some("Image, pasted-1.png"));
        assert_eq!(help_of(&rt, "chip-thumb-0").as_deref(), Some("pasted-1.png"), "its tooltip is its name");
        assert!(!texts(&rt).contains(&"pasted-1.png".to_owned()), "no name is written");
        assert_eq!(rect(&rt, "chip-thumb-0")[2..], [attach::thumb::SIDE; 2]);
        let drawn = thumb_colours(&mut rt, 0);
        assert!(drawn.starts_with(PASTED_INK), "the image's pixels fill the square: {drawn}");
        let remove = crate::ui_tests::on_screen(&rt).into_iter().find(|e| e.key.as_deref() == Some("chip-remove-0")).unwrap();
        assert_eq!(remove.accessible_name.as_deref(), Some("Remove pasted-1.png"));
        let (square, x) = (rect(&rt, "chip-thumb-0"), remove.rect);
        let corner = [square[0] + square[2], square[1]];
        assert!(x[0] < corner[0] && corner[0] < x[0] + x[2] && x[1] <= corner[1] && corner[1] < x[1] + x[3], "{x:?} holds the corner {corner:?}");
        crate::ui::phone_box::tests::pick_file(&mut rt);
        let path = on_disk("thumbs", "plan.pdf", 1000);
        rt.resolve_file_dialog_files(Some(vec![path.clone()])).unwrap();
        rt.frame(1.0 / 60.0);
        assert_eq!(text_of(&rt, "chip-name-1").as_deref(), Some("plan.pdf"));
        assert!(!has(&rt, "chip-thumb-1"), "a PDF keeps the chip with its name");
        drop(rt);
        let mut rt = start(rune::prefs::Prefs::at(&file));
        until(&mut rt, |st| thumb_ready(st, 0));
        assert_eq!(attach::thumb::named(&rt, 0).as_deref(), Some("Image, pasted-1.png"));
        assert!(thumb_colours(&mut rt, 0).starts_with(PASTED_INK), "the restored draft draws it again");
        assert_eq!(text_of(&rt, "chip-name-1").as_deref(), Some("plan.pdf"));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A 24 by 4 PNG in three bands of 8 pixels: red, green, blue.
    fn banded_png() -> Vec<u8> {
        let img = ::image::RgbaImage::from_fn(24, 4, |x, _| match x / 8 {
            0 => ::image::Rgba([255, 0, 0, 255]),
            1 => ::image::Rgba([0, 255, 0, 255]),
            _ => ::image::Rgba([0, 0, 255, 255]),
        });
        let mut out = std::io::Cursor::new(Vec::new());
        ::image::DynamicImage::ImageRgba8(img).write_to(&mut out, ::image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn a_wide_image_is_cropped_to_fill_its_square_not_stretched_or_fitted() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        paste_png(&mut rt, banded_png());
        until(&mut rt, |st| thumb_ready(st, 0));
        // Cropped to fill, only the middle band reaches the square; stretched, all three would,
        // and fitted, the background would show above and below.
        let drawn = thumb_colours(&mut rt, 0);
        assert!(drawn.starts_with("bg=#00e000"), "the green band fills the square: {drawn}");
        assert!(!drawn.contains("#e00000") && !drawn.contains("#0000e0"), "no red or blue band reaches it: {drawn}");
    }

    #[test]
    fn an_image_upload_draws_its_progress_and_a_failed_one_its_retry_over_the_thumbnail() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        paste_image(&mut rt);
        until(&mut rt, |st| thumb_ready(st, 0));
        fake.hold_uploads();
        crate::ui_tests::tap(&mut rt, "send");
        fake.wait_for_half_sent();
        rt.frame(1.0 / 60.0);
        assert_eq!(text_of(&rt, "chip-status-0").as_deref(), Some("Uploading 49%"));
        assert!(!has(&rt, "chip-name-0"), "the thumbnail stands, not the name chip");
        let (square, status) = (rect(&rt, "chip-thumb-0"), rect(&rt, "chip-status-0"));
        assert!(status[0] >= square[0] && status[0] + status[2] <= square[0] + square[2], "{status:?} in {square:?}");
        assert!(status[1] >= square[1] && status[1] + status[3] <= square[1] + square[3] + 0.5, "{status:?} in {square:?}");
        // The label wraps onto a second line in the narrow square, so its percentage is not cut.
        assert!(status[3] > 20.0, "the status wraps rather than truncates: {status:?}");
        fake.release_uploads();
        until(&mut rt, sent_back);
        let mut rt = opened(&fake, PHONE, 10);
        paste_image(&mut rt);
        until(&mut rt, |st| thumb_ready(st, 0));
        fake.answer_uploads(Some((413, r#"{"error":"size"}"#)));
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, sent_back);
        assert!(has(&rt, "chip-thumb-0") && has(&rt, "chip-status-0") && has(&rt, "chip-retry-0"));
        assert!(!has(&rt, "chip-name-0"));
        fake.answer_uploads(None);
        crate::ui_tests::tap(&mut rt, "chip-retry-0");
        until(&mut rt, |st| sent_back(st) && shown(st).is_some_and(|t| t.draft.text.is_empty()));
        assert!(files_sent(&fake).last().is_some_and(|f| f.as_array().is_some_and(|a| a.len() == 1)), "the retried image went with the post");
    }

    #[test]
    fn an_image_that_cannot_be_decoded_or_whose_copy_is_gone_keeps_the_chip_with_its_name() {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-thread-thumbs-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        rt.update(|st, tx| attach::add(st, attach::Target::Reply(10), vec![("broken.heic".into(), b"not an image".to_vec())], tx));
        paste_image(&mut rt);
        until(&mut rt, |st| thumb_ready(st, 1) && thumb_not(st, 0));
        rt.frame(1.0 / 60.0);
        assert_eq!(text_of(&rt, "chip-name-0").as_deref(), Some("broken.heic"), "what failed is named");
        assert!(!has(&rt, "chip-thumb-0"));
        drop(rt);
        // The pasted image's copy is lost before the draft is restored.
        let copies: Vec<_> = std::fs::read_dir(dir.join("attached")).unwrap().map(|e| e.unwrap().path()).collect();
        copies.iter().for_each(|c| std::fs::remove_file(c).unwrap());
        let mut rt = runtime(&fake, rune::prefs::Prefs::at(&file), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.files.len() == 2 && t.idle()));
        until(&mut rt, |st| thumb_not(st, 1));
        rt.frame(1.0 / 60.0);
        assert_eq!(text_of(&rt, "chip-name-1").as_deref(), Some("pasted-1.png"));
        assert!(!has(&rt, "chip-thumb-1"), "a gone copy shows its name");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// Thread 10 with the owner's post `words` carrying file `file`, or none.
    fn with_owner_files(words: &str, file: Option<u64>) -> String {
        let mut body: serde_json::Value =
            serde_json::from_str(&with_owner_post(words, crate::ui_tests::NOW + 1000)).unwrap();
        let files: Vec<_> = file
            .into_iter()
            .map(|id| serde_json::json!({"id": id, "name": "pasted-1.png", "kind": "png", "size": 70,
                "width": 4, "height": 4, "removed": false, "missing": false}))
            .collect();
        body["posts"].as_array_mut().unwrap().last_mut().unwrap()["files"] = files.into();
        body.to_string()
    }

    /// Sends "Yes" with a pasted image and no answer, the thread then reading `after`.
    fn unanswered_with_a_file(after: String) -> (Arc<Fake>, Runtime<State>) {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 10);
        paste_image(&mut rt);
        type_reply(&mut rt, "Yes");
        fake.lose_writes(true);
        fake.after_write("POST /api/topics/10/reply", "/api/topics/10", after);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.as_ref().is_none_or(|u| u.check != Check::Reading))
        });
        (fake, rt)
    }

    #[test]
    fn a_reply_with_files_and_no_answer_is_found_by_its_text_and_its_files() {
        let (fake, mut rt) = unanswered_with_a_file(with_owner_files("Yes", Some(101)));
        assert!(read(&mut rt, |st| shown(st).unwrap().unsure.is_none()));
        assert_eq!(draft_text(&mut rt), "", "the post is there: the draft is done with");
        assert!(!has(&rt, "chip-0"), "and so are its files");
        assert_eq!(writes(&fake, 10, "reply").len(), 1, "nothing is sent again");
    }

    #[test]
    fn a_post_with_the_same_words_and_not_the_same_files_is_not_the_reply() {
        let (_, mut rt) = unanswered_with_a_file(with_owner_files("Yes", None));
        assert!(read(&mut rt, |st| shown(st).unwrap().unsure.as_ref().is_some_and(|u| u.check == Check::Missing)));
        assert_eq!(draft_text(&mut rt), "Yes");
        assert!(has(&rt, "chip-0"));
    }

    /// Thread 500: one post with an image, a document, and a removed and a missing file.
    pub(crate) fn with_files(fake: &Fake) {
        fake.serve(
            "/api/topics/500",
            serde_json::json!({"id": 500, "title": "Files", "state": "open",
                "members": ["design"], "posts": [{
                    "id": 1, "at": 1_796_209_800_000_i64, "sender": "design", "kind": "reply",
                    "text": "Here", "files": [
                        {"id": 7, "name": "wide.png", "kind": "png", "size": 3000, "width": 1600, "height": 800,
                         "removed": false, "missing": false},
                        {"id": 11, "name": "a.png", "kind": "png", "size": 300, "width": 100, "height": 100,
                         "removed": false, "missing": false},
                        {"id": 12, "name": "b.png", "kind": "png", "size": 300, "width": 100, "height": 100,
                         "removed": false, "missing": false},
                        {"id": 8, "name": "plan.pdf", "kind": "pdf", "size": 182_044, "width": null, "height": null,
                         "removed": false, "missing": false},
                        {"id": 9, "name": "old.txt", "kind": "text", "size": 10, "width": null, "height": null,
                         "removed": true, "missing": false},
                        {"id": 10, "name": "lost.zip", "kind": "zip", "size": 10, "width": null, "height": null,
                         "removed": false, "missing": true},
                    ]}]})
            .to_string(),
        );
        fake.file(7, &png(1600, 800));
    }

    #[test]
    fn a_post_draws_its_image_in_reserved_space_and_other_files_as_rows() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        let [_, _, w, h] = rect(&rt, "file-7");
        let post = rect(&rt, "body-1");
        assert!(w <= post[2] + 0.5 && h <= image::TALL, "no wider than the post: {w}x{h}");
        assert!((w / h - 2.0).abs() < 0.01, "its space is held from its size before it is read: {w}x{h}");
        let (a, b) = (rect(&rt, "file-11"), rect(&rt, "file-12"));
        assert_eq!((a[1], a[2], a[3]), (b[1], 100.0, 100.0), "small images share a row");
        assert!(b[0] > a[0] + a[2]);
        assert!(a[1] > rect(&rt, "file-7")[1], "the wide one fills its own");
        until(&mut rt, |st| shown(st).is_some_and(|t| image::loaded(&t.origin, 7)));
        let words = texts(&rt);
        for w in ["PDF", "plan.pdf", "182.0 KB", "old.txt was removed", "lost.zip is missing"] {
            assert!(words.contains(&w.to_owned()), "{w}: {words:?}");
        }
        crate::ui_tests::tap(&mut rt, "file-8");
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.take_url_requests(), [format!("{KEPT}/files/8")]);
    }

    /// Opens image 7 by a press and waits for its pixels.
    pub(crate) fn image_open(rt: &mut Runtime<State>) {
        crate::ui_tests::tap(rt, "file-7");
        until(rt, |st| matches!(st.top(), Screen::Image(i) if image::full_loaded(&i.origin, i.id)));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn zoomed(rt: &mut Runtime<State>) -> bool {
        read(rt, |st| matches!(st.top(), Screen::Image(i) if i.zoom.zoomed()))
    }

    #[test]
    fn an_image_opens_full_size_and_back_closes_it_on_the_phone_and_the_mac() {
        for (size, name) in [(PHONE, "image-390"), (WIDE, "image-1200")] {
            let fake = Arc::new(Fake::console());
            with_files(&fake);
            let mut rt = opened(&fake, size, 500);
            image_open(&mut rt);
            assert_eq!(text_of(&rt, "image-name").as_deref(), Some("wide.png"));
            let full = rect(&rt, "image-full");
            assert!(full[2] > size.0 * 0.8 && full[2] <= size.0, "fitted to the width: {full:?}");
            assert!((full[2] / full[3] - 2.0).abs() < 0.01, "its shape kept: {full:?}");
            compare(&mut rt, name);
            crate::ui_tests::tap(&mut rt, "back");
            until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            assert!(!has(&rt, "image"));
            assert!(has(&rt, "file-7"));
        }
    }

    #[test]
    fn the_back_swipe_closes_an_image() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        image_open(&mut rt);
        rt.touch(1, rune::TouchPhase::Started, 5.0, 320.0, 0.0);
        rt.touch(1, rune::TouchPhase::Moved, 105.0, 320.0, 0.4);
        rt.frame(0.4);
        rt.touch(1, rune::TouchPhase::Moved, 205.0, 320.0, 0.8);
        rt.frame(0.4);
        rt.touch(1, rune::TouchPhase::Ended, 205.0, 320.0, 1.0);
        rt.frame(0.2);
        until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
    }

    #[test]
    fn a_pinch_zooms_an_image_and_the_scroll_wheel_does_not() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, WIDE, 500);
        image_open(&mut rt);
        let [x, y, w, h] = rect(&rt, "image-stage");
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        rt.wheel(cx, cy, -120.0);
        rt.frame(1.0 / 60.0);
        assert!(!zoomed(&mut rt), "the wheel does not zoom");
        rt.pointer_move(cx, cy);
        rt.magnify_event(rune::MagnifyEvent::new(0.5).at(w / 2.0, h / 2.0));
        rt.frame(1.0 / 60.0);
        assert!(zoomed(&mut rt), "a pinch does");
    }

    #[test]
    fn two_fingers_pinch_and_drag_an_image_on_the_phone() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        image_open(&mut rt);
        let [x, y, w, h] = rect(&rt, "image-stage");
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        assert!(!zoomed(&mut rt));
        rt.touch(1, rune::TouchPhase::Started, cx - 40.0, cy, 0.0);
        rt.touch(2, rune::TouchPhase::Started, cx + 40.0, cy, 0.01);
        rt.touch(1, rune::TouchPhase::Moved, cx - 50.0, cy, 0.02);
        rt.touch(2, rune::TouchPhase::Moved, cx + 50.0, cy, 0.03);
        rt.frame(0.04);
        rt.touch(1, rune::TouchPhase::Moved, cx - 80.0, cy, 0.05);
        rt.touch(2, rune::TouchPhase::Moved, cx + 80.0, cy, 0.06);
        rt.frame(0.07);
        assert!(zoomed(&mut rt), "a spread of two fingers zooms");
        let before = rect(&rt, "image-full");
        rt.touch(1, rune::TouchPhase::Moved, cx - 50.0, cy + 20.0, 0.08);
        rt.touch(2, rune::TouchPhase::Moved, cx + 110.0, cy + 20.0, 0.09);
        rt.frame(0.4);
        let after = rect(&rt, "image-full");
        assert!(after[0] != before[0] || after[1] != before[1], "a drag pans: {before:?} to {after:?}");
        rt.touch(2, rune::TouchPhase::Ended, cx + 110.0, cy + 20.0, 0.10);
        rt.touch(1, rune::TouchPhase::Ended, cx - 50.0, cy + 20.0, 0.11);
        rt.frame(0.4);
        crate::ui_tests::tap(&mut rt, "back");
        until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
    }

    #[test]
    fn an_image_opens_with_every_pixel_it_has_up_to_the_texture_limit() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        // File 7 is 3000 pixels wide: more than a tile is read at, less than the limit.
        fake.file(7, &png(3000, 1500));
        let mut rt = opened(&fake, PHONE, 500);
        image_open(&mut rt);
        assert_eq!(image::full_size(KEPT, 7), Some((3000, 1500)));
        crate::ui_tests::tap(&mut rt, "back");
        until(&mut rt, |st| matches!(st.top(), Screen::Thread(_)));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(image::full_size(KEPT, 7), None, "it is let go when its screen closes");
    }

    #[test]
    fn a_picture_over_8192_a_side_is_read_and_scaled_down_as_a_tile_and_at_full_size() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        fake.file(7, &png(9000, 100));
        let mut rt = opened(&fake, PHONE, 500);
        until(&mut rt, |_| image::loaded(KEPT, 7));
        let (w, h) = image::tile_size(KEPT, 7).expect("the tile is read");
        assert!(w <= 1200 && w > 1000 && h < 20, "a tile scaled to its side: {w}x{h}");
        image_open(&mut rt);
        let (w, h) = image::full_size(KEPT, 7).expect("the full-size image is read");
        assert!(w <= 8192 && w > 8000 && h < 100, "scaled to the texture limit: {w}x{h}");
    }

    #[test]
    fn tiles_that_land_after_they_are_asked_for_are_trimmed_to_the_budget_by_the_app() {
        let fake = Arc::new(Fake::console());
        // Sixteen pictures in one post, each read when it nears the screen: all are asked for in
        // one frame, while none has landed and so none holds a byte.
        let n = 16_u64;
        let files: Vec<_> = (0..n)
            .map(|i| {
                serde_json::json!({"id": 20 + i, "name": format!("p{i}.png"), "kind": "png",
                    "size": 3000, "width": 100, "height": 100, "removed": false, "missing": false})
            })
            .collect();
        fake.serve(
            "/api/topics/501",
            serde_json::json!({"id": 501, "title": "Many", "state": "open",
                "members": ["design"], "posts": [{
                    "id": 1, "at": 1_796_209_800_000_i64, "sender": "design", "kind": "reply",
                    "text": "Here", "files": files}]})
            .to_string(),
        );
        let big = png(2048, 2048);
        for i in 0..n {
            fake.file(20 + i, &big);
        }
        let mut rt = opened(&fake, PHONE, 501);
        // The last asked for is the newest, so it stays.
        until(&mut rt, |_| image::loaded(KEPT, 20 + n - 1));
        // Each landing queues a trim run on a later frame, and the others may land after the
        // newest. A tile still being read holds no bytes, so the first trim can bring the bytes
        // under the budget while others are in flight; one that lands then is over the budget
        // until its own trim runs (t-1233). Wait until no held tile is being read, so none can land
        // later, and the bytes are within the budget; assert on what that wait saw.
        let seen = std::cell::Cell::new((0, 0));
        crate::ui_tests::until_within(&mut rt, std::time::Duration::from_secs(60), |_| {
            // Count the reads first: with none left, no landing can fall between the two
            // observations, so the bytes read next include every landing.
            let none_reading = image::reading() == 0;
            let (held, bytes) = image::held();
            seen.set((held, bytes));
            none_reading && held < n as usize && bytes <= image::TILE_BYTES
        });
        let (held, bytes) = seen.get();
        assert!(held < n as usize, "the oldest are let go as the rest land: {held} held");
        assert!(bytes <= image::TILE_BYTES, "{bytes} bytes held");
    }

    #[test]
    fn a_tile_that_failed_is_read_again_when_it_nears_the_screen() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        // The fake holds no bytes for file 12: the tile's read fails, as it does offline.
        until(&mut rt, |_| image::tile_failed(KEPT, 12));
        assert!(!image::loaded(KEPT, 12));
        fake.file(12, &png(100, 100));
        // It nears the screen again.
        rt.update(|st, _| image::want(st, KEPT, 12));
        until(&mut rt, |_| image::loaded(KEPT, 12));
        assert!(!image::tile_failed(KEPT, 12));
    }

    #[test]
    fn an_image_that_cannot_be_read_says_so_and_retry_reads_it_again() {
        let fake = Arc::new(Fake::console());
        with_files(&fake);
        let mut rt = opened(&fake, PHONE, 500);
        // The fake holds no bytes for file 12: the read fails, as it does offline.
        crate::ui_tests::tap(&mut rt, "file-12");
        until(&mut rt, |_| image::full_failed(KEPT, 12));
        assert!(has(&rt, "image-failed"), "the screen says so");
        assert!(!has(&rt, "image-loading"));
        crate::ui::icons::assert_glyph(&rt, "image-retry", "Retry");
        fake.file(12, &png(100, 100));
        crate::ui_tests::tap(&mut rt, "image-retry");
        until(&mut rt, |_| image::full_loaded(KEPT, 12));
        assert!(has(&rt, "image-full"));
        assert!(!has(&rt, "image-failed"));
    }

    #[test]
    fn a_file_sent_before_a_reply_with_no_answer_is_uploaded_again_when_sent_a_day_later() {
        static CLOCK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(crate::ui_tests::NOW);
        let fake = Arc::new(Fake::console());
        let mut rt = crate::ui_tests::runtime_on(&fake, kept(KEPT), PHONE, || {
            CLOCK.load(std::sync::atomic::Ordering::SeqCst)
        });
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        paste_image(&mut rt);
        type_reply(&mut rt, "Yes");
        fake.lose_writes(true);
        fake.after_write("POST /api/topics/10/reply", "/api/topics/10", with_owner_files("Yes", None));
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| t.idle() && !t.sending && t.unsure.as_ref().is_some_and(|u| u.check == Check::Missing))
        });
        assert_eq!(fake.uploads().len(), 1);
        // The post is not there, so the draft is sent again; the hour its file's id lasts is over.
        CLOCK.store(crate::ui_tests::NOW + crate::ui_tests::DAY, std::sync::atomic::Ordering::SeqCst);
        fake.answer_writes(200, r#"{"ok":true}"#);
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| sent_back(st) && shown(st).is_some_and(|t| t.files.is_empty()));
        assert_eq!(fake.uploads().len(), 2, "the file goes up again from its copy");
        assert!(files_sent(&fake).last().is_some_and(|f| f.as_array().is_some_and(|a| a.len() == 1)), "the retried image went with the post");
    }

    #[test]
    fn a_file_whose_copy_cannot_be_kept_is_not_attached_and_the_owner_is_told() {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-nocopy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // A file where the folder of copies belongs: it cannot be made.
        std::fs::write(dir.join("attached"), b"in the way").unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
        paste_image(&mut rt);
        assert!(!has(&rt, "chip-0"), "a file that would not survive a restart is not shown as attached");
        assert!(texts(&rt).contains(&"Could not keep pasted-1.png on this device.".to_owned()));
        assert_eq!(read(&mut rt, |st| crate::prefs::get::<serde_json::Value>(&st.prefs, &attach::key(&draft_key(KEPT, 10)))), None);
        std::fs::remove_dir_all(&dir).ok();
    }
}
