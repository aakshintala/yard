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

pub(in crate::ui) mod conversation;
pub(super) mod direct;
mod entry;
mod head;
mod open;
mod reads;
pub(in crate::ui) use open::build;
#[cfg(test)]
use open::open_as;
pub(crate) use open::{open, open_at, open_bare};
pub(super) use open::{open_over, open_over_at};
#[cfg(test)]
use reads::landed;
pub(in crate::ui) use reads::refresh_host;
use reads::{load, reload};
pub(super) use reads::{pulled, tick, top_shown, uncover};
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
    pub(super) reach: Rc<Cell<Option<[f32; 2]>>>,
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
    let last = open.find(|id| matches!(st.conversation_at(*id), Screen::Channel(_)))?;
    st.conversation_screens_mut().find_map(|(id, s)| match s {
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
    for (_, s) in st.conversation_screens_mut() {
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

pub(super) use visit::gate;

/// Picks the model or the effort of the box's next message.
pub(super) fn set_pick(st: &mut State, group: Group, value: Option<String>) {
    let Some(c) = find(st) else {
        return;
    };
    c.draft.picked.set(group, value);
    keep(st);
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
        let open = c.draft.lists_skills();
        c.draft.changed(&names, true);
        if c.draft.lists_skills() && !open {
            super::skills::opened(st);
        }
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
        if let Some(row) = c.draft.marked_skill(&names) {
            tx.scroll_into_view(row);
        }
        keep(st);
        return true;
    }
    !st.device.phone && mac_box::key(st, Target::NewThread, ev, tx)
}

fn pick(st: &mut State, named: Named) {
    rename(st);
    if let Some(c) = find(st) {
        c.draft.pick_with_names(named, &c.names);
    }
    keep(st);
}

pub(crate) fn view(c: &Channel, k: &Kit, back: bool, device: &Device) -> El {
    super::conversation::Conversation::channel(c, k, device).mount(
        col()
            .key("channel")
            .w_full()
            .h_full()
            .child(super::hide::head(c, back, k, device))
            .child(card::rule(device, k)),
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
