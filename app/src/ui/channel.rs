//! A channel and a role's page (console-api.md, Amendment 2026-12-05 (5), "Inside a channel or a
//! role", and the box from Amendment 2026-12-07 (17)). Threads never close, so an entry has no
//! Done (app.md, A thread's actions). One entry per thread, by when it started, the oldest at
//! the top, with a line for each day; it opens at the newest. The header's quiet line counts the
//! threads and those that need the owner. The box at the foot starts a thread there.

use crate::ui::Fit as _;
use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use rune::{El, KeyEvent, ScrollPos, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, Kit};

use super::attach::{self, Attached, Target};
use super::compose::{self, Draft, Named, Names, Saved};
use super::model_pick::{self, Group};
use super::{Device, Screen, State, card, home, mac_box, mark, rich};
use crate::client::ReadError;
use crate::client::nav::Nav;
use crate::client::thread::Post;
use crate::client::topics::{self, Page, Row};
use crate::client::works::Change;
use entry::{day, hm};

pub(in crate::ui) use unread::{dwell, nav_landed, seek};

pub(super) mod direct;
mod entry;
mod head;
mod rows;
mod send;
mod unread;
pub(super) mod visit;
pub(in crate::ui) use entry::mark_of;
pub(super) use head::head;
#[cfg(test)]
use send::now_ms;
pub(super) use send::send;
use send::{Check, Proof, Unsure, prove};

/// Where the screen is: a channel, or the threads between the owner and a role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// A channel, and the name it is shown by.
    Channel(topics::Channel, String),
    Role(String),
}

impl Place {
    pub(crate) fn title(&self) -> String {
        match self {
            Place::Channel(_, name) => name.clone(),
            Place::Role(role) => home::name(role),
        }
    }

    /// Where the box's draft is kept between visits and launches.
    fn key(&self) -> String {
        match self {
            Place::Channel(topics::Channel::General, _) => "draft:general".into(),
            Place::Channel(topics::Channel::Work(slug), _) => format!("draft:work:{slug}"),
            Place::Role(role) => format!("draft:role:{role}"),
        }
    }

    /// Where a send of its box that got no answer is kept until a read says whether it went.
    fn unsure_key(&self) -> String {
        format!("unsure:{}", self.key())
    }

    /// The `in` of `POST /api/seen`, which marks every thread here read.
    fn within(&self) -> String {
        match self {
            Place::Channel(topics::Channel::General, _) => "general".into(),
            Place::Channel(topics::Channel::Work(slug), _) => slug.clone(),
            Place::Role(role) => format!("role:{role}"),
        }
    }

    /// Where its box sends when the text names nowhere else: the channel, or the role.
    fn start(&self) -> Named {
        match self {
            Place::Channel(topics::Channel::General, _) => Named::Channel(None),
            Place::Channel(topics::Channel::Work(slug), _) => Named::Channel(Some(slug.clone())),
            Place::Role(role) => Named::Tag(role.clone()),
        }
    }
}

/// What the box of `place` lists, with or without a nav read. A role's page has the Direct box,
/// which offers no "all".
fn names_of(place: &Place, nav: Option<&Nav>) -> Names {
    let mut names = nav.map(Names::of).unwrap_or_default();
    if !matches!(place, Place::Role(_)) {
        names.roles = compose::with_all(names.roles);
    }
    names
}

pub(crate) enum Read {
    Loading,
    Ready,
    Failed,
}

pub(crate) struct Channel {
    pub(crate) place: Place,
    pub(crate) read: Read,
    /// The threads, oldest first.
    pub(crate) rows: Vec<Row>,
    /// The page of older threads to read on reaching the top; none on the last.
    next_before: Option<i64>,
    /// Every unread thread in the channel, loaded or not: the console's count at the last read,
    /// less the threads read here since. It does not move as older pages load.
    count: u32,
    /// The root of the oldest unread thread, as the console last said.
    oldest: Option<u64>,
    /// The thread the step is going to, which is on an older page: pages load until it is drawn.
    seek: Option<u64>,
    /// Reads of the channel's newest page that have landed.
    reads: u32,
    /// A read of older threads is out.
    older: bool,
    seek_fails: u32,
    seek_due: Option<f64>,
    seek_reach: Option<[f32; 2]>,
    covered: bool,
    /// Mark all read is out: what it cleared at the press (`unread.rs`).
    all: Option<unread::All>,
    /// A nav read was out when Mark all read answered: it lands with the old count, and the
    /// channel's own count stands in the left column instead.
    nav_hold: bool,
    /// The nav Home last read: the marks, and the names the box's panels list.
    pub(super) nav: Option<Nav>,
    names: Names,
    pub(crate) draft: Draft,
    /// The box was opened from Home, Inbox or System, so its empty text is "New thread" and not
    /// the place's; its message still goes to the place.
    bare: bool,
    /// The files attached to the draft.
    pub(crate) files: Vec<Attached>,
    pub(crate) sending: bool,
    /// Why the last send failed.
    pub(crate) line: Option<String>,
    /// A Hide or Show of this channel is out, or its answer is being checked (`hide.rs`).
    pub(super) hiding: bool,
    /// Its shelf is on top: the Shelf glyph shows pressed (`shelf::sync`).
    pub(super) shelf_open: bool,
    /// Its role's sheet is on top: the name in the head shows pressed (`sheet::sync`).
    pub(super) about_open: bool,
    /// The send that got no answer, until a read says whether it went through.
    unsure: Option<Unsure>,
    /// Bumped by every read of the newest page; an answer to an older one changes nothing.
    round: u64,
    /// The read of the newest page that is out.
    fresh: Option<u64>,
    /// Where the list's viewport and each entry are, in window points, as last laid out.
    view: Option<[f32; 4]>,
    /// The top of the rows as last laid out, in window points.
    start: f32,
    /// The blank over a short list's rows, held once a post is opened so it grows downwards
    /// (console-api.md, "Text cut short"). `None` keeps the rows at the foot.
    blank: Option<f32>,
    rects: HashMap<u64, [f32; 4]>,
    /// The threads and messages on screen, as the list last reported them: only their places
    /// above are current.
    near: Vec<u64>,
    /// Where the foot of each entry with no reply is: its last line, or "Show more" when its
    /// root is cut.
    feet: HashMap<u64, [f32; 4]>,
    /// Cut roots opened with "Show more": the whole text once the thread's read lands.
    whole: HashMap<u64, Option<crate::client::thread::Post>>,
    /// Since when, on the app's clock, each unread entry with no reply has had its foot on
    /// screen.
    dwell: HashMap<u64, f64>,
    /// The entry the new-replies button stepped to last.
    stepped: Option<u64>,
    /// The Direct message to scroll to once the conversation is drawn (Inbox, t-1169).
    goto: Option<u64>,
    /// Layouts of the list since its rows last changed. The first places the list before it
    /// sticks to the bottom, so the top is not taken as reached until the second.
    laid: u8,
    /// Where the list is and how far it can scroll, `[offset, max]`, as the last layout since its
    /// rows changed reported it.
    reach: Rc<Cell<Option<[f32; 2]>>>,
    /// As `reach`, but not forgotten when the rows change: says on leaving whether the reader was
    /// scrolled up.
    last: Rc<Cell<Option<[f32; 2]>>>,
    /// Where a kept page's list is yet to be put (`visit.rs`).
    restore: Option<visit::Scroll>,
    /// The page has been kept since it left the stack.
    stored: bool,
    /// Its kept older rows are yet to be read again since it was opened (`visit::catch_up`).
    recheck: bool,
    /// The session generation its content was read in.
    session: u64,
    /// A read of a round before this one was asked for in a session that has ended since.
    ended_round: u64,
    /// The page is on screen: a read that follows another stops when it is not (`visit::gate`).
    shown: Arc<AtomicBool>,
    pull_armed: bool,
    pull_busy: bool,
    /// The console its rows were read from: the root's images are read from there.
    origin: String,
    /// On a role's page, its standing topic with the owner, whose row is not in `rows`.
    pub(in crate::ui) standing: Option<u64>,
    /// The standing topic's posts after its root, oldest first: the conversation's messages.
    pub(crate) messages: Vec<Post>,
    /// The threads rooted at those messages, from the Direct read (D-998-1).
    pub(crate) threads: Vec<crate::client::topics::DmThread>,
    /// The messages that hold the owner's unread mark, from the Direct read.
    pub(crate) unread_marks: Vec<u64>,
    /// The newest standing post `yardd` was told the owner has seen.
    marked: u64,
    /// A tell of the newest standing post is out.
    marking: bool,
    /// Home's nav landed with a post of the conversation counted unread that is yet to be marked
    /// seen, and the role's count was held at what was drawn ([`direct::hold`]).
    held: bool,
    /// The newest message as last laid out: its id and place in window points.
    foot: Option<(u64, [f32; 4])>,
    /// Ticks whose words a long press has opened.
    ticks: HashSet<u64>,
}

impl Channel {
    pub(crate) fn new(place: Place, nav: Option<Nav>, saved: Option<Saved>) -> Channel {
        let names = names_of(&place, nav.as_ref());
        let draft = match saved {
            Some(saved) => Draft::restored(saved).placed(place.start()),
            None => Draft::at(place.start()),
        };
        Channel {
            bare: false,
            place,
            read: Read::Loading,
            rows: Vec::new(),
            next_before: None,
            count: 0,
            oldest: None,
            seek: None,
            reads: 0,
            older: false,
            seek_fails: 0,
            seek_due: None,
            seek_reach: None,
            covered: false,
            all: None,
            nav_hold: false,
            nav,
            names,
            draft,
            files: Vec::new(),
            sending: false,
            line: None,
            hiding: false,
            shelf_open: false,
            about_open: false,
            unsure: None,
            round: 0,
            fresh: None,
            view: None,
            start: 0.0,
            blank: None,
            rects: HashMap::new(),
            near: Vec::new(),
            feet: HashMap::new(),
            whole: HashMap::new(),
            dwell: HashMap::new(),
            stepped: None,
            goto: None,
            laid: 0,
            reach: Rc::default(),
            last: Rc::default(),
            restore: None,
            stored: false,
            recheck: false,
            session: 0,
            ended_round: 0,
            shown: Arc::new(AtomicBool::new(true)),
            pull_armed: true,
            pull_busy: false,
            origin: String::new(),
            standing: None,
            messages: Vec::new(),
            threads: Vec::new(),
            unread_marks: Vec::new(),
            marked: 0,
            marking: false,
            held: false,
            foot: None,
            ticks: HashSet::new(),
        }
    }

    /// The session ended: what was read in it goes, and no read asked for in it lands. The
    /// draft, files and unsure send stay.
    pub(super) fn ended(&mut self) {
        self.round += 1;
        self.ended_round = self.round;
        self.read = Read::Loading;
        self.rows.clear();
        self.messages.clear();
        self.threads.clear();
        self.unread_marks.clear();
        self.next_before = None;
        self.standing = None;
        self.count = 0;
        self.oldest = None;
        self.whole.clear();
        self.rects.clear();
        self.feet.clear();
        self.dwell.clear();
        self.seek = None;
        self.stepped = None;
        self.all = None;
        self.restore = None;
        self.recheck = false;
        self.fresh = None;
        self.older = false;
        self.pull_busy = false;
        self.relaid();
    }

    /// The rows changed: the list is laid out again before it is measured.
    fn relaid(&mut self) {
        self.laid = 0;
        self.reach.set(None);
    }

    /// End a seek and discard all of its retry state.
    fn clear_seek(&mut self) {
        self.seek = None;
        self.seek_due = None;
        self.seek_fails = 0;
        self.seek_reach = None;
    }

    /// Ignore the gap while the list is being laid out again after a failed read.
    fn seek_scrolled(&mut self) -> bool {
        if self.seek_due.is_some()
            && matches!((self.seek_reach, self.reach.get()), (Some(was), Some(now)) if was != now)
        {
            self.clear_seek();
            true
        } else {
            false
        }
    }

    /// A box as a new one starts in this place.
    fn blank(&self) -> Draft {
        if self.bare {
            Draft::new()
        } else {
            Draft::at(self.place.start())
        }
    }

    /// A send got no answer and no read has yet found that it did not go through.
    pub(super) fn checking(&self) -> bool {
        self.unsure
            .as_ref()
            .is_some_and(|u| u.check != Check::Missing)
    }

    /// The line under the page's list: why the last send failed, or that one may not have gone.
    fn said(&self) -> Option<String> {
        match &self.unsure {
            Some(u) if u.check == Check::Reading => None,
            Some(_) => Some("This may not have sent.".into()),
            None => self.line.clone(),
        }
    }
}

/// The channel on the stack, the last opened. A place picked replaces the one before, so there is
/// one, but for a role's page opened over its sheet on a narrow window ([`open_over`]).
fn find(st: &mut State) -> Option<&mut Channel> {
    let mut open = st.nav.entries().iter().rev().copied();
    let last = open.find(|id| matches!(st.screen(*id), Screen::Channel(_)))?;
    st.screens.iter_mut().find_map(|(id, s)| match s {
        Screen::Channel(c) if *id == last => Some(c),
        _ => None,
    })
}

/// Opens or shuts the words of post `post`'s tick (`thread/tick.rs`).
pub(in crate::ui) fn toggle_tick(st: &mut State, post: u64) {
    if let Some(c) = find(st)
        && !c.ticks.remove(&post)
    {
        c.ticks.insert(post);
    }
}

/// Shows a channel's new settings on its page, if it is open: the name at the top and the box,
/// and what the box's panels and More read from the nav.
pub(super) fn edited(st: &mut State, slug: &str, change: &Change) {
    for (_, s) in &mut st.screens {
        let Screen::Channel(c) = s else { continue };
        let Place::Channel(topics::Channel::Work(of), name) = &mut c.place else {
            continue;
        };
        if of != slug {
            continue;
        }
        if let Some(new) = &change.name {
            name.clone_from(new);
        }
        if let Some(nav) = c.nav.as_mut()
            && let Some(w) = nav.works.iter_mut().find(|w| w.slug == slug)
        {
            change.apply(w);
            c.names = names_of(&c.place, Some(nav));
        }
    }
}

/// Where the open channel's list is, when it has been laid out.
pub(super) fn view_of(st: &mut State) -> Option<[f32; 4]> {
    find(st).and_then(|c| c.view)
}

/// A channel that takes the place of another in the same column is laid out at the same rect, so
/// Rune does not report it again: it starts with the rect the one it replaced had.
pub(super) fn set_view(st: &mut State, view: [f32; 4]) {
    if let Some(c) = find(st) {
        c.view.get_or_insert(view);
    }
}

/// Where the open channel's list is and how far it scrolls, `[offset, max]` (`0` max when no taller
/// than its view), once its threads are read and it is laid out with them, and whether older
/// threads are yet to be read.
pub(super) fn list_reach(st: &mut State) -> Option<([f32; 2], bool)> {
    let c = find(st).filter(|c| matches!(c.read, Read::Ready))?;
    Some((c.reach.get()?, c.next_before.is_some() || c.older))
}

/// Where the list of a channel was scrolled when an image or a text file covered it.
pub(super) struct Covered {
    key: String,
    /// The thread or message at the top, and where its top was from the list's.
    at: (u64, f32),
    /// The cover has closed: the list is put back there once it is laid out again.
    closed: bool,
}

/// The open channel's list, when scrolled up from its foot.
pub(super) fn covered(st: &mut State) -> Option<Covered> {
    let c = find(st)?;
    let [y, max] = c.reach.get()?;
    if y >= max - 0.5 {
        return None;
    }
    Some(Covered {
        key: c.place.key(),
        at: visit::top(c)?,
        closed: false,
    })
}

/// Scrolls the list back once it is uncovered. Returns what is still to do and whether anything
/// changed.
pub(super) fn uncovered(st: &mut State, list: Covered, tx: &mut Tx) -> (Option<Covered>, bool) {
    let Some(c) = find(st).filter(|c| c.place.key() == list.key) else {
        return (None, false);
    };
    if !list.closed {
        // Forgotten, so the next place reported is of the list laid out again.
        c.reach.set(None);
        let closed = true;
        return (Some(Covered { closed, ..list }), true);
    }
    if c.reach.get().is_none() {
        return (Some(list), false);
    }
    let (id, dy) = list.at;
    if let Some(key) = rows::key(c, id) {
        tx.scroll_to_anchor(rune::ScrollAnchor::new(key, f64::from(-dy)));
    }
    (None, true)
}

/// Opens `place` from Home, and reads its threads.
pub(crate) fn open(st: &mut State, place: Place) {
    open_as(st, place, false);
}

/// Opens `place` and, once its messages are drawn, scrolls to the message `post`.
pub(crate) fn open_at(st: &mut State, place: Place, post: u64) {
    open_as(st, place, false);
    if let Some(c) = find(st) {
        c.goto = Some(post);
    }
}

/// Opens `place` for a new thread asked from Home, Inbox or System: the box reads "New thread"
/// and its message goes to the place without a name in it.
pub(crate) fn open_bare(st: &mut State, place: Place) {
    open_as(st, place, true);
}

fn open_as(st: &mut State, place: Place, bare: bool) {
    let mut c = build(st, place, bare);
    visit::restore(st, &mut c);
    super::open_place(st, Screen::Channel(c));
    visit::again(st);
    load(st, None);
}

/// Opens a Direct conversation over Recent on a narrow window, at its message if given.
pub(super) fn open_over_at(st: &mut State, place: Place, post: Option<u64>) {
    open_over(st, place);
    if let Some(c) = find(st) {
        c.goto = post;
    }
}

/// Opens `place` over the screens there, on a narrow window: Back returns to the one on top.
pub(super) fn open_over(st: &mut State, place: Place) {
    let mut c = build(st, place, false);
    visit::restore(st, &mut c);
    super::push(st, Screen::Channel(c));
    load(st, None);
}

/// The page of `place`, with the draft and files it was left with.
fn build(st: &mut State, place: Place, bare: bool) -> Channel {
    let nav = home::nav(st).cloned();
    let saved = crate::prefs::get::<Saved>(&st.prefs, &place.key());
    let mut c = Channel::new(place, nav, saved);
    c.session = super::signin::signed(st);
    if bare {
        c.bare = true;
        c.draft = c.draft.unplaced();
    }
    c.files = attach::restored(st, &c.place.key());
    c.unsure = crate::prefs::get::<Unsure>(&st.prefs, &c.place.unsure_key());
    c
}

/// The files of the open channel's draft, and where they are kept.
pub(super) fn files(st: &mut State) -> Option<(String, &mut Vec<Attached>)> {
    find(st).map(|c| (attach::key(&c.place.key()), &mut c.files))
}

/// Whether the open channel's box is sending.
pub(super) fn busy(st: &mut State) -> bool {
    find(st).is_some_and(|c| c.sending)
}

fn paste(st: &mut State, content: &rune::ClipboardContent, tx: &mut Tx) -> bool {
    mac_box::paste(st, Target::NewThread, content)
        || attach::paste(st, Target::NewThread, content, tx)
}

/// Reads immediately when the open channel is pulled beyond its top.
pub(super) fn pulled(st: &mut State) -> bool {
    let Some(c) = find(st) else { return false };
    let offset = c.reach.get().map_or(0.0, |r| r[0]);
    if !super::pull::pulled(offset, &mut c.pull_armed) || c.pull_busy {
        return false;
    }
    c.pull_busy = true;
    load(st, None);
    true
}

/// Reads the newest page again on the page's schedule, unless a read of it is out. Returns
/// whether a read started.
pub(super) fn tick(st: &mut State) -> bool {
    if !unread::drawn(st) {
        return false;
    }
    match find(st) {
        Some(c) if c.fresh.is_none() => {
            load(st, None);
            true
        }
        _ => false,
    }
}

pub(super) use visit::gate;

/// Remember a hidden channel and refresh it as soon as it is drawn again.
pub(super) fn uncover(st: &mut State) -> bool {
    let drawn = unread::drawn(st);
    let Some(c) = find(st) else { return false };
    if !drawn {
        c.covered = true;
        c.clear_seek();
        return false;
    }
    if !c.covered || c.fresh.is_some() {
        return false;
    }
    c.covered = false;
    load(st, None);
    true
}

/// Keeps the box's draft for the next visit, or forgets it when it is as a new box starts.
fn keep(st: &mut State) {
    let Some(c) = find(st) else {
        return;
    };
    let key = c.place.key();
    let saved = c.draft.saved();
    let _ = if saved == c.blank().saved() {
        st.prefs.remove(&key)
    } else {
        crate::prefs::set(&mut st.prefs, &key, &saved)
    };
}

/// Picks the model or the effort of the box's next message.
pub(super) fn set_pick(st: &mut State, group: Group, value: Option<String>) {
    let Some(c) = find(st) else {
        return;
    };
    c.draft.picked.set(group, value);
    keep(st);
}

/// Reads a page of threads: the newest with no `before`, else the page older than it.
fn load(st: &mut State, before: Option<i64>) {
    let (Some(handle), Some(origin)) = (st.handle.clone(), st.kept()) else {
        return;
    };
    let since = super::signin::signed(st);
    let Some(c) = find(st) else {
        return;
    };
    let place = c.place.clone();
    c.origin = origin.clone();
    if before.is_some() {
        c.older = true;
    }
    if before.is_none() {
        c.round += 1;
        c.fresh = Some(c.round);
        // A read that starts after a send with no answer is the one that checks it.
        if let Some(u) = c.unsure.as_mut().filter(|u| u.check != Check::Missing) {
            u.read = Some(c.round);
        }
    }
    let round = c.round;
    // The oldest and newest kept rows, while the older of them are to be read again.
    let kept = (before.is_none() && c.recheck)
        .then(|| Some((c.rows.first()?.id, c.rows.last()?.id)))
        .flatten();
    let shown = Arc::clone(&c.shown);
    // The send this read checks, when there is one.
    let probe = c
        .unsure
        .clone()
        .filter(|u| before.is_none() && u.check != Check::Missing);
    let fetch = Arc::clone(&st.fetch);
    let asked = place.clone();
    let spawned = rune::task::spawn("channel", move || {
        let answer = match &asked {
            Place::Channel(channel, _) => topics::get(&*fetch, &origin, channel, before),
            Place::Role(role) => crate::client::direct::get(&*fetch, &origin, role, before),
        };
        let mut proof = match (&answer, &probe) {
            (Ok(page), Some(u)) => prove(&*fetch, &origin, page, u),
            _ => Proof::default(),
        };
        if let Some(u) = &probe
            && let Some(dest) = &u.destination
        {
            let same = match &asked {
                Place::Role(role) => dest.strip_prefix("role:") == Some(role.as_str()),
                Place::Channel(channel, _) if dest != "owner:*" && !dest.starts_with("role:") => {
                    *channel
                        == if dest.is_empty() {
                            topics::Channel::General
                        } else {
                            topics::Channel::Work(dest.clone())
                        }
                }
                _ => false,
            };
            if !same {
                let result = if let Some(role) = dest.strip_prefix("role:") {
                    crate::client::direct::get(&*fetch, &origin, role, None)
                } else {
                    let target = if dest.is_empty() || dest == "owner:*" {
                        topics::Channel::General
                    } else {
                        topics::Channel::Work(dest.clone())
                    };
                    topics::get(&*fetch, &origin, &target, None)
                };
                let mut destination_proof = result
                    .as_ref()
                    .map(|page| prove(&*fetch, &origin, page, u))
                    .unwrap_or_default();
                // An unaddressed send can be General or Direct with the triage role. If General
                // did not find it, check all the owner's threads before offering Send again.
                let result = if dest == "owner:*"
                    && result.as_ref().is_ok_and(|page| {
                        !page
                            .topics
                            .iter()
                            .any(|r| u.sent(r, &destination_proof.full))
                    })
                    && !destination_proof.failed
                {
                    let all = topics::owner_threads(&*fetch, &origin).map(|mut page| {
                        page.topics.retain(|row| row.work.is_none());
                        page
                    });
                    destination_proof = all
                        .as_ref()
                        .map(|page| prove(&*fetch, &origin, page, u))
                        .unwrap_or_default();
                    all
                } else {
                    result
                };
                proof.destination =
                    Some((result, destination_proof.full, destination_proof.failed));
            }
        }
        if let (Ok(page), None) = (&answer, before) {
            proof.standing = direct::read(&*fetch, &origin, page);
        }
        proof.session = since;
        if let (Ok(page), Some(kept)) = (&answer, kept) {
            proof.caught = Some(visit::catch_up(
                &*fetch, &origin, &asked, page, kept, &shown,
            ));
        }
        handle.update(move |st, _| landed(st, &asked, before, round, answer, proof));
    });
    if spawned.is_err() {
        landed(
            st,
            &place,
            before,
            round,
            Err(ReadError::NoAnswer),
            Proof::default(),
        );
    }
}

fn landed(
    st: &mut State,
    asked: &Place,
    before: Option<i64>,
    round: u64,
    answer: Result<Page, ReadError>,
    proof: Proof,
) {
    #[cfg(test)]
    {
        st.landed += 1;
    }
    let now = st.clock;
    let Some(c) = find(st).filter(|c| c.place.key() == asked.key()) else {
        // A page under another one takes no answer: it reads again once it is on top.
        for (_, s) in &mut st.screens {
            if let Screen::Channel(c) = s
                && c.place.key() == asked.key()
            {
                c.older &= before.is_none();
                if before.is_none() && c.round == round {
                    c.fresh = None;
                    c.pull_busy = false;
                }
            }
        }
        return;
    };
    if round < c.ended_round {
        return;
    }
    let mut sent = false;
    if before.is_none() {
        // A read superseded by a newer one is out of date, and may predate a thread just sent.
        if c.round != round {
            return;
        }
        c.fresh = None;
        c.pull_busy = false;
        if let Some(u) = c.unsure.as_mut().filter(|u| u.read == Some(round)) {
            u.read = None;
            let (checked, full, failed, standing) = match &proof.destination {
                Some((result, full, failed)) => (result, full, *failed, None),
                None => (&answer, &proof.full, proof.failed, proof.standing.as_ref()),
            };
            match checked {
                Err(_) => u.check = Check::Failed,
                Ok(page) if page.topics.iter().any(|r| u.sent(r, full)) => sent = true,
                // On a role's page the send is a reply in the standing topic.
                Ok(_) if standing.is_some_and(|s| u.said(&s.posts)) => sent = true,
                // A thread that may be it, or the standing topic, could not be read: the answer
                // is not known, so the send is not offered again.
                Ok(_) if failed || standing.is_some_and(|s| s.posts.is_err()) => {
                    u.check = Check::Failed
                }
                Ok(_) => u.check = Check::Missing,
            }
        }
    }
    if sent && let Some(u) = c.unsure.take() {
        // The thread is there: the draft that sent it is done with, unless it was edited since.
        let current = c.draft.sending(&c.names);
        if current.text == u.text
            && u.destination.as_ref().is_none_or(|dest| {
                *dest == send::destination(&current)
                    || (dest.is_empty() && c.draft.named().contains(&Named::Channel(None)))
            })
        {
            c.draft = c.blank();
        }
        keep(st);
        attach::sent(st, Target::NewThread, &u.files);
    }
    if find(st).is_some_and(|c| !c.checking()) {
        let _ = st.prefs.remove(&asked.unsure_key());
    }
    let Some(c) = find(st).filter(|c| c.place.key() == asked.key()) else {
        return;
    };
    let standing = proof.standing;
    match (answer, before) {
        (Ok(mut page), None) => {
            // What an ended session read is not joined to what this one reads.
            if std::mem::replace(&mut c.session, proof.session) != proof.session
                && matches!(c.read, Read::Ready)
            {
                c.rows.clear();
                c.messages.clear();
                c.next_before = None;
                c.read = Read::Loading;
            }
            // The standing topic is the conversation, drawn as its messages, not as an entry.
            c.standing = page.standing;
            let told = page.unread;
            page.topics.retain(|r| Some(r.id) != page.standing);
            let mut moved = false;
            if page.threads != c.threads {
                c.threads = std::mem::take(&mut page.threads);
                moved = true;
            }
            if page.marked != c.unread_marks {
                c.unread_marks = std::mem::take(&mut page.marked);
                moved = true;
            }
            if let Some(s) = standing {
                match s.posts {
                    Ok(posts) if posts != c.messages => {
                        c.messages = posts;
                        moved = true;
                    }
                    Ok(_) => {}
                    // The conversation cannot be shown, and a page without it would read as
                    // an empty one: the page fails and offers to try again. A read again that
                    // fails keeps the messages drawn.
                    Err(_) if !matches!(c.read, Read::Ready) => {
                        c.read = Read::Failed;
                        return;
                    }
                    Err(_) => {}
                }
            } else if !c.messages.is_empty() {
                c.messages.clear();
                moved = true;
            }
            // Older threads already read stay, below the newest page, when the page still meets
            // them; else more than a page has arrived between, and they are read again.
            let oldest = page.topics.first().map(|r| r.id);
            let meets = page.next_before.is_none()
                || oldest.is_some_and(|a| c.rows.iter().any(|o| o.id >= a));
            let reader = (!meets && !c.rows.is_empty())
                .then(|| visit::reader(c))
                .flatten();
            let mut rows: Vec<Row> = c
                .rows
                .iter()
                .filter(|o| meets && oldest.is_some_and(|a| o.id < a))
                .filter(|o| page.topics.iter().all(|r| r.id != o.id))
                .cloned()
                .collect();
            let mut next = if rows.is_empty() {
                page.next_before
            } else {
                c.next_before
            };
            if let Some(mut caught) = proof.caught {
                c.recheck = !caught.done;
                if meets && !caught.rows.is_empty() {
                    // The pages read again stand for the kept rows from their cursor up.
                    let from = caught.next.map_or(0, |at| u64::try_from(at).unwrap_or(0));
                    rows.retain(|r| r.id < from);
                    if rows.is_empty() {
                        next = caught.next;
                    }
                    caught.rows.retain(|r| {
                        page.topics.iter().all(|n| n.id != r.id) && Some(r.id) != c.standing
                    });
                    rows.append(&mut caught.rows);
                }
            }
            // What the console says is read is read here, on the older rows too.
            if let Some(u) = &told {
                let first = u.oldest.unwrap_or(u64::MAX);
                for r in rows.iter_mut().filter(|r| r.id < first) {
                    (r.unread, r.marked) = (false, false);
                }
            }
            rows.extend(page.topics);
            // The reader's thread went with the older rows: the list opens at its foot.
            if let Some(id) = reader
                && rows.iter().all(|r| r.id != id)
                && c.messages.iter().all(|m| m.id != id)
            {
                c.restore = Some(visit::Scroll::Foot);
            }
            // The console counts the whole channel; with no word from it, the rows are all there is.
            (c.count, c.oldest) = match told {
                Some(u) => (u.count, u.oldest),
                None => (
                    rows.iter().filter(|r| r.new_replies()).count() as u32,
                    rows.iter().find(|r| r.new_replies()).map(|r| r.id),
                ),
            };
            if let Some(all) = c.all.as_mut() {
                all.mask(&mut rows, &mut c.count, &mut c.oldest);
            }
            c.reads += 1;
            // Nothing is redrawn, or placed again, for a read that found nothing new.
            if moved || rows != c.rows || next != c.next_before || !matches!(c.read, Read::Ready) {
                c.rows = rows;
                c.next_before = next;
                c.relaid();
            }
            c.read = Read::Ready;
        }
        // The rows this page was to join were dropped since it was asked for.
        (Ok(_), Some(before)) if c.next_before != Some(before) => c.older = false,
        (Ok(page), Some(_)) => {
            c.relaid();
            let mut rows = page.topics;
            rows.retain(|r| c.rows.iter().all(|o| o.id != r.id) && Some(r.id) != c.standing);
            // A page read before the press brings back the marks it cleared.
            if let Some(all) = c.all.as_mut() {
                all.hide_older(&mut rows);
            }
            rows.append(&mut c.rows);
            c.rows = rows;
            c.next_before = page.next_before;
            c.older = false;
            c.seek_fails = 0;
            c.seek_due = None;
        }
        // Older threads that fail to read stay unread; reaching the top again asks again.
        (Err(_), Some(_)) => {
            let reach = c.reach.get();
            c.relaid();
            c.older = false;
            if c.seek.is_some() {
                c.seek_fails = c.seek_fails.saturating_add(1);
                c.seek_due = Some(
                    now + match c.seek_fails {
                        1 => 1.0,
                        2 => 2.0,
                        _ => 10.0,
                    },
                );
                c.seek_reach = reach;
            }
        }
        // A read again that fails keeps what is drawn.
        (Err(_), None) if matches!(c.read, Read::Ready) => {}
        (Err(_), None) => c.read = Read::Failed,
    }
    if before.is_none() {
        direct::settled(st);
    }
}

fn reload(st: &mut State) {
    if let Some(c) = find(st) {
        c.read = Read::Loading;
    }
    load(st, None);
}

/// The top of the list is on screen: read the page of older threads, when there is one.
pub(super) fn top_shown(st: &mut State) {
    let Some(c) = find(st) else {
        return;
    };
    if let (Some(before), false, Read::Ready) = (c.next_before, c.older, &c.read) {
        load(st, Some(before));
    }
}

/// The box's hook: `None` while its channel slides off the stack, still drawn (t-1255).
fn edit(st: &mut State) -> Option<&mut TextEdit> {
    let phone = st.device.phone;
    let edit = &mut find(st)?.draft.edit;
    rich::ensure(edit, phone);
    Some(edit)
}

/// The box's text, while its channel is open.
pub(super) fn draft(st: &mut State) -> Option<&mut TextEdit> {
    find(st).map(|c| &mut c.draft.edit)
}

/// Takes the roles and channels of the nav as it stands: a role may have been named since the
/// screen opened.
pub(super) fn rename(st: &mut State) {
    let Some(place) = find(st).map(|c| c.place.clone()) else {
        return;
    };
    if let Some(names) = home::nav_now(st).map(|n| names_of(&place, Some(n)))
        && let Some(c) = find(st)
    {
        c.names = names;
    }
}

pub(super) fn changed(st: &mut State) {
    rename(st);
    if let Some(c) = find(st) {
        let names = c.names.clone();
        c.draft.changed(&names, true);
    }
    keep(st);
}

/// `changed` for text put in as it stands: nothing in it is read as typed.
pub(super) fn pasted(st: &mut State) {
    rename(st);
    if let Some(c) = find(st) {
        let names = c.names.clone();
        c.draft.pasted(&names, true);
    }
    keep(st);
}

fn key(st: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    // On iPhone Tab is still the way to the rows' Copy buttons; only the Mac's box picks with it.
    if st.device.phone && ev.key == rune::Key::Tab {
        return false;
    }
    rename(st);
    let Some(c) = find(st) else {
        return false;
    };
    let names = c.names.clone();
    let taken = c.draft.key(&names, ev);
    if taken {
        keep(st);
        return true;
    }
    !st.device.phone && mac_box::key(st, Target::NewThread, ev, tx)
}

fn pick(st: &mut State, named: Named) {
    if let Some(c) = find(st) {
        c.draft.pick(named);
    }
    keep(st);
}

fn list(c: &Channel, k: &Kit, device: &Device) -> El {
    // Chat is at most 860 points wide, centred in the column (console-api.md, "The Mac's shell, from 900px").
    let mut rows = col().w_full().max_w(CHAT).grow(1.0).pb(8.0).child(
        // The top of the list: once it is on screen, the page of older threads is read.
        el().key("channel-top").w_full().h(1.0).on_layout(
            |st: &mut State, [_, y, _, _]: [f32; 4]| {
                if let Some(c) = find(st) {
                    c.start = y;
                }
                let shown = find(st)
                    .filter(|c| c.laid >= 2)
                    .and_then(|c| c.view)
                    .is_some_and(|[_, top, _, h]| y >= top - 1.0 && y <= top + h);
                // Its own move counts as a layout: the list's rect may not change again once it
                // has stuck to the bottom, and the top is reached by scrolling.
                if let Some(c) = find(st) {
                    c.laid = c.laid.saturating_add(1);
                }
                if shown
                    && find(st).is_some_and(|c| {
                        c.seek_scrolled();
                        c.seek_due.is_none()
                    })
                {
                    top_shown(st);
                }
            },
        ),
    );
    rows = match c.blank {
        Some(blank) => rows.pt(blank),
        None => rows.justify_end(),
    };
    if c.pull_busy {
        rows = rows.child(
            row().w_full().justify_center().py(8.0).child(
                rune_kit::Spinner::new()
                    .size(18.0)
                    .color(k.c.text_muted)
                    .build(k)
                    .key("channel-pull-spinner"),
            ),
        );
    }
    match c.read {
        Read::Loading => {
            rows = rows.child(
                text("Loading")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .px(16.0)
                    .key("channel-loading"),
            )
        }
        Read::Failed => {
            rows = rows.child(
                col()
                    .px(16.0)
                    .gap(8.0)
                    .child(
                        text("Could not read the threads")
                            .font(k.ty.ui)
                            .color(k.c.text_base)
                            .key("channel-error"),
                    )
                    .child(
                        row().child(
                            Button::new("Try again")
                                .on_press(reload)
                                .build(k)
                                .key("channel-try-again"),
                        ),
                    ),
            )
        }
        Read::Ready if c.rows.is_empty() && c.messages.is_empty() => {
            rows = rows.child(
                text("No threads yet")
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .px(16.0)
                    .fit(k)
                    .key("channel-empty"),
            )
        }
        Read::Ready => rows = rows.child(rows::stack(c, day, k, device)),
    }
    let (reach, last) = (Rc::clone(&c.reach), Rc::clone(&c.last));
    card::follow(
        col()
            .key("channel-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .items_center()
            .scroll(ScrollSpec::stick_bottom())
            .always_bounce_y(true)
            .on_scroll_offset(move |at: ScrollPos| {
                reach.set(Some([at.offset[1], at.max[1]]));
                last.set(reach.get());
            })
            .keyboard_dismiss_mode(rune::KeyboardDismissMode::OnDrag)
            .on_layout(|st: &mut State, rect: [f32; 4]| {
                if let Some(c) = find(st) {
                    c.view = Some(rect);
                    c.laid = c.laid.saturating_add(1);
                }
                direct::check(st);
            })
            .child(rows),
        device,
    )
}

/// The foot: why a send failed, the open panel, the files attached, and the box. A drop on it
/// attaches to the box.
fn foot(c: &Channel, k: &Kit, device: &Device) -> El {
    let mut out = col()
        .key("compose-foot")
        .w_full()
        .px(12.0)
        .pt(4.0)
        .pb(12.0)
        .gap(6.0)
        .on_drop_files(|st: &mut State, paths, tx| {
            attach::dropped(st, Some(Target::NewThread), paths, tx)
        });
    if let Some(line) = c.said() {
        out = out.child(
            text(line)
                .font(k.ty.small)
                .color(k.c.text_base)
                .wrap()
                .key("compose-line"),
        );
    }
    if let Some(panel) = compose::panel(&c.draft, &c.names, pick, k) {
        out = out.child(panel);
    }
    let chips = attach::chips(&c.files, Target::NewThread, c.sending, k);
    let hooks = compose::Hooks {
        edit,
        changed,
        key,
        send,
        paste,
    };
    let offer = model_pick::offer_new(&c.draft.sending(&c.names), c.nav.as_ref());
    let open = device.picking == Some(Target::NewThread);
    let picker = model_pick::control(
        Target::NewThread,
        offer,
        &c.draft.picked,
        open,
        c.sending,
        device.phone,
        k,
    );
    if device.phone {
        return out.child(super::phone_box::channel(
            c, chips, hooks, device, picker, k,
        ));
    }
    let (sending, checking) = (c.sending, c.checking());
    let field = mac_box::area(
        compose::area(&c.draft, sending, &c.draft.placeholder(&c.files), hooks)
            .selection_color(crate::ui::theme::selection(k)),
        Target::NewThread,
        1,
        device,
    )
    .build(k)
    .key("compose-text");
    let send = super::icons::send(match (sending, checking) {
        (true, _) => "Sending",
        (_, true) => "Checking",
        _ => "Send",
    })
    .disabled(sending || checking || c.draft.blank())
    .on_press(|st: &mut State| send(st))
    .build(k)
    .key("compose-send");
    let parts = mac_box::Parts {
        to: Target::NewThread,
        edit: &c.draft.edit,
        field,
        send,
        sending,
        attach: true,
        picker,
    };
    out.children(chips)
        .child(mac_box::view(parts, device, k).key("compose"))
}

pub(crate) fn view(c: &Channel, k: &Kit, back: bool, device: &Device) -> El {
    col()
        .key("channel")
        .w_full()
        .h_full()
        .child(super::hide::head(c, back, k, device))
        .child(card::rule(device, k))
        .child(
            // The pill floats over the top of the list.
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(list(c, k, device))
                .children(unread::pill(c, k)),
        )
        .child(
            row()
                .w_full()
                .justify_center()
                .child(foot(c, k, device).max_w(CHAT)),
        )
}

/// The widest chat is drawn, the list and the box under it alike.
const CHAT: f32 = 860.0;

#[cfg(test)]
#[path = "channel_files_tests.rs"]
pub(crate) mod files_tests;

#[cfg(test)]
#[path = "channel_unread_tests.rs"]
mod unread_tests;

#[cfg(test)]
pub(crate) mod tests;
