//! A channel and a role's page (console-api.md, Amendment 2026-12-05 (5), "Inside a channel or a
//! role", and the box from Amendment 2026-12-07 (17)). Threads never close, so an entry has no
//! Done (app.md, A thread's actions). One entry per thread, by when it started, the oldest at
//! the top, with a line for each day; it opens at the newest. The header's quiet line counts the
//! threads and those that need the owner. The box at the foot starts a thread there.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rune::{El, KeyEvent, ScrollPos, ScrollSpec, TextEdit, Tx, col, el, row, text};
use rune_kit::{Button, Kit};
use serde::{Deserialize, Serialize};

use super::attach::{self, Attached, Target};
use super::compose::{self, Draft, Named, Names, Saved};
use super::{Device, Screen, State, card, home, mac_box, mark, rich};
use crate::client::nav::Nav;
use crate::client::picture::WriteError;
use crate::client::thread::Post;
use crate::client::topics::{self, Page, Row};
use crate::client::ReadError;
use entry::{day, day_line, entry, hm};

pub(in crate::ui) use unread::{dwell, nav_landed, seek};

pub(super) mod direct;
mod entry;
mod head;
mod unread;
pub(in crate::ui) use direct::add_quote;
pub(in crate::ui) use entry::mark_of;
pub(super) use head::head;

/// Where the screen is: a channel, or the threads between the owner and a role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// A channel, and the name it is shown by.
    Channel(topics::Channel, String),
    Role(String),
}

impl Place {
    pub fn title(&self) -> String {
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

pub enum Read {
    Loading,
    Ready,
    Failed,
}

/// Whether a send that got no answer went through, as the read after it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Check {
    /// No read has ended yet.
    #[default]
    Reading,
    /// The last read failed; the next refresh reads again.
    Failed,
    /// A read found no such thread: the draft may be sent again.
    Missing,
}

/// A send that got no answer: what was sent, when it started, and what the read after it found
/// (D-298-1). It is kept with the app's settings too, so that leaving the channel while a send
/// is out does not turn it back into a draft that Send offers again before a read has said
/// whether it went through.
#[derive(Clone, Serialize, Deserialize)]
struct Unsure {
    text: String,
    /// The files the send carried: they leave the draft if it went.
    #[serde(default)]
    files: Vec<u64>,
    /// When the send started, in milliseconds since 1970 UTC.
    since: i64,
    /// The read of the list that is out to check it.
    #[serde(skip)]
    read: Option<u64>,
    #[serde(skip)]
    check: Check,
}

impl Unsure {
    /// `r` may be the thread this send started: the owner's, at or after the send.
    fn mine(&self, r: &Row) -> bool {
        r.from.as_deref().is_none_or(|f| f == "owner") && r.at >= self.since
    }

    /// The standing topic holds this send: a post of the owner's, at or after it, with its text.
    fn said(&self, posts: &Result<Vec<Post>, ReadError>) -> bool {
        posts.as_ref().is_ok_and(|posts| {
            posts
                .iter()
                .any(|p| p.sender == "owner" && p.at >= self.since && p.text == self.text)
        })
    }

    /// `r` is the thread this send started: the owner's, at or after the send, with its text. A
    /// row whose text was cut holds only the first 600 bytes, so it counts once `full` has read
    /// its thread and found the whole text equal.
    fn sent(&self, r: &Row, full: &[u64]) -> bool {
        self.mine(r)
            && if r.root_more {
                full.contains(&r.id)
            } else {
                r.root_text == self.text
            }
    }
}

/// What reading the threads of a cut row found: the ids whose whole root text is the draft's, and
/// whether some such read failed.
#[derive(Default)]
struct Proof {
    full: Vec<u64>,
    failed: bool,
    /// On a role's page, its standing topic as read with the newest page.
    standing: Option<direct::Standing>,
}

/// Reads the thread of each row of `page` that may be the send `u` and whose text was cut.
fn prove(fetch: &dyn crate::client::Fetch, origin: &str, page: &Page, u: &Unsure) -> Proof {
    let mut proof = Proof::default();
    for r in page
        .topics
        .iter()
        .filter(|r| r.root_more && u.mine(r) && u.text.starts_with(&r.root_text))
    {
        match crate::client::thread::get(fetch, origin, r.id) {
            Ok(t) if t.posts.first().is_some_and(|p| p.text == u.text) => proof.full.push(r.id),
            Ok(_) => {}
            Err(_) => proof.failed = true,
        }
    }
    proof
}

/// Now, in milliseconds since 1970 UTC.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

pub struct Channel {
    pub place: Place,
    pub read: Read,
    /// The threads, oldest first.
    pub rows: Vec<Row>,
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
    /// Mark all read is out: what it cleared at the press (`unread.rs`).
    all: Option<unread::All>,
    /// A nav read was out when Mark all read answered: it lands with the old count, and the
    /// channel's own count stands in the left column instead.
    nav_hold: bool,
    /// The nav Home last read: the marks, and the names the box's panels list.
    pub(super) nav: Option<Nav>,
    names: Names,
    pub draft: Draft,
    /// The box was opened from Home, Inbox or System, so its empty text is "New thread" and not
    /// the place's; its message still goes to the place.
    bare: bool,
    /// The files attached to the draft.
    pub files: Vec<Attached>,
    pub sending: bool,
    /// Why the last send failed.
    pub line: Option<String>,
    /// A Hide or Show of this channel is out, or its answer is being checked (`hide.rs`).
    pub(super) hiding: bool,
    /// Its shelf is on top: the Shelf glyph shows pressed (`shelf::sync`).
    pub(super) shelf_open: bool,
    /// The send that got no answer, until a read says whether it went through.
    unsure: Option<Unsure>,
    /// Bumped by every read of the newest page; an answer to an older one changes nothing.
    round: u64,
    /// The read of the newest page that is out.
    fresh: Option<u64>,
    /// Where the list's viewport and each entry are, in window points, as last laid out.
    view: Option<[f32; 4]>,
    rects: HashMap<u64, [f32; 4]>,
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
    pull_armed: bool,
    pull_busy: bool,
    /// The console its rows were read from: the root's images are read from there.
    origin: String,
    /// On a role's page, its standing topic with the owner, whose row is not in `rows`.
    pub(in crate::ui) standing: Option<u64>,
    /// The standing topic's posts after its root, oldest first: the conversation's messages.
    pub messages: Vec<Post>,
    /// The threads rooted at those messages, from the Direct read (D-998-1).
    pub threads: Vec<crate::client::topics::DmThread>,
    /// The newest standing post `yardd` was told the owner has seen.
    marked: u64,
    /// A tell of the newest standing post is out.
    marking: bool,
    /// Home's nav landed with a post of the conversation counted unread that is yet to be marked
    /// seen, and the role's count was held at what was drawn ([`direct::hold`]).
    held: bool,
    /// The newest message as last laid out: its id and place in window points.
    foot: Option<(u64, [f32; 4])>,
}

impl Channel {
    pub fn new(place: Place, nav: Option<Nav>, saved: Option<Saved>) -> Channel {
        let names = nav.as_ref().map(Names::of).unwrap_or_default();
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
            unsure: None,
            round: 0,
            fresh: None,
            view: None,
            rects: HashMap::new(),
            feet: HashMap::new(),
            whole: HashMap::new(),
            dwell: HashMap::new(),
            stepped: None,
            goto: None,
            laid: 0,
            reach: Rc::default(),
            pull_armed: true,
            pull_busy: false,
            origin: String::new(),
            standing: None,
            messages: Vec::new(),
            threads: Vec::new(),
            marked: 0,
            marking: false,
            held: false,
            foot: None,
        }
    }

    /// The rows changed: the list is laid out again before it is measured.
    fn relaid(&mut self) {
        self.laid = 0;
        self.reach.set(None);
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
        self.unsure.as_ref().is_some_and(|u| u.check != Check::Missing)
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

/// The channel on the stack. At most one is open: a place picked replaces the one before.
fn find(st: &mut State) -> Option<&mut Channel> {
    let open = st.nav.entries().to_vec();
    st.screens
        .iter_mut()
        .filter(|(id, _)| open.contains(id))
        .find_map(|(_, s)| match s {
            Screen::Channel(c) => Some(c),
            _ => None,
        })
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

/// Opens `place` from Home, and reads its threads.
pub fn open(st: &mut State, place: Place) {
    open_as(st, place, false);
}

/// Opens `place` and, once its messages are drawn, scrolls to the message `post`.
pub fn open_at(st: &mut State, place: Place, post: u64) {
    open_as(st, place, false);
    if let Some(c) = find(st) {
        c.goto = Some(post);
    }
}

/// Opens `place` for a new thread asked from Home, Inbox or System: the box reads "New thread"
/// and its message goes to the place without a name in it.
pub fn open_bare(st: &mut State, place: Place) {
    open_as(st, place, true);
}

fn open_as(st: &mut State, place: Place, bare: bool) {
    let nav = home::nav(st).cloned();
    let saved = crate::prefs::get::<Saved>(&st.prefs, &place.key());
    let mut c = Channel::new(place, nav, saved);
    if bare {
        c.bare = true;
        c.draft = c.draft.unplaced();
    }
    c.files = attach::restored(st, &c.place.key());
    c.unsure = crate::prefs::get::<Unsure>(&st.prefs, &c.place.unsure_key());
    super::open_place(st, Screen::Channel(c));
    load(st, None);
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
    match find(st) {
        Some(c) if c.fresh.is_none() => {
            load(st, None);
            true
        }
        _ => false,
    }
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

/// Reads a page of threads: the newest with no `before`, else the page older than it.
fn load(st: &mut State, before: Option<i64>) {
    let (Some(handle), Some(origin)) = (st.handle.clone(), st.kept()) else {
        return;
    };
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
        if let (Ok(page), None) = (&answer, before) {
            proof.standing = direct::read(&*fetch, &origin, page);
        }
        handle.update(move |st, _| landed(st, &asked, before, round, answer, proof));
    });
    if spawned.is_err() {
        landed(st, &place, before, round, Err(ReadError::NoAnswer), Proof::default());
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
    let Some(c) = find(st).filter(|c| c.place == *asked) else {
        return;
    };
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
            match &answer {
                Err(_) => u.check = Check::Failed,
                Ok(page) if page.topics.iter().any(|r| u.sent(r, &proof.full)) => sent = true,
                // On a role's page the send is a reply in the standing topic.
                Ok(_) if proof.standing.as_ref().is_some_and(|s| u.said(&s.posts)) => sent = true,
                // A thread that may be it, or the standing topic, could not be read: the answer
                // is not known, so the send is not offered again.
                Ok(_) if proof.failed || proof.standing.as_ref().is_some_and(|s| s.posts.is_err()) => {
                    u.check = Check::Failed
                }
                Ok(_) => u.check = Check::Missing,
            }
        }
    }
    if sent && let Some(u) = c.unsure.take() {
        // The thread is there: the draft that sent it is done with, unless it was edited since.
        if c.draft.new_thread().text == u.text {
            c.draft = c.blank();
        }
        keep(st);
        attach::sent(st, Target::NewThread, &u.files);
    }
    if find(st).is_some_and(|c| !c.checking()) {
        let _ = st.prefs.remove(&asked.unsure_key());
    }
    let Some(c) = find(st).filter(|c| c.place == *asked) else {
        return;
    };
    let standing = proof.standing;
    match (answer, before) {
        (Ok(mut page), None) => {
            // The standing topic is the conversation, drawn as its messages, not as an entry.
            c.standing = page.standing;
            let told = page.unread;
            page.topics.retain(|r| Some(r.id) != page.standing);
            let mut moved = false;
            if page.threads != c.threads {
                c.threads = std::mem::take(&mut page.threads);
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
            // Older threads already read stay, below the newest page.
            let oldest = page.topics.first().map(|r| r.id);
            let mut rows: Vec<Row> = c
                .rows
                .iter()
                .filter(|o| oldest.is_some_and(|a| o.id < a))
                .filter(|o| page.topics.iter().all(|r| r.id != o.id))
                .cloned()
                .collect();
            let next = if rows.is_empty() {
                page.next_before
            } else {
                c.next_before
            };
            rows.extend(page.topics);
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
        }
        // Older threads that fail to read stay unread; reaching the top again asks again.
        (Err(_), Some(_)) => {
            c.relaid();
            c.older = false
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

pub(super) fn changed(st: &mut State) {
    if let Some(c) = find(st) {
        let names = c.names.clone();
        c.draft.changed(&names, true);
    }
    keep(st);
}

/// `changed` for text put in as it stands: nothing in it is read as typed.
pub(super) fn pasted(st: &mut State) {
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

/// Sends the box: uploads each file attached, then starts the thread its picks give with them
/// once every upload has gone, then reads the list again. A failed upload leaves it unsent.
pub(super) fn send(st: &mut State) {
    send_as(st, false);
}

/// Sends the box; `again` when it is the one sent by itself after sign-in, which is not sent a
/// third time.
fn send_as(st: &mut State, again: bool) {
    let (Some(handle), Some(origin)) = (st.handle.clone(), st.kept()) else {
        return;
    };
    let wake = attach::waker(Some(handle.clone()));
    let dir = st.attached.clone();
    let Some(c) = find(st) else {
        return;
    };
    // With nothing written but the names picked, there is no message; after a send with no
    // answer, Send waits for a read to say whether it went through.
    if c.sending || c.draft.blank() || c.checking() {
        return;
    }
    let mut new = c.draft.new_thread();
    c.sending = true;
    c.line = None;
    c.unsure = None;
    c.draft.panel = None;
    let place = c.place.clone();
    let files = c.files.clone();
    let _ = st.prefs.remove(&place.unsure_key());
    let since = now_ms();
    let fetch = Arc::clone(&st.fetch);
    let text = new.text.clone();
    let spawned = rune::task::spawn("new-thread", move || {
        let up = attach::upload(&*fetch, &origin, dir.as_deref(), &files, since, &wake);
        let sent = match &up.failed {
            None => {
                new.files = up.all();
                Some(topics::start(&*fetch, &origin, &new))
            }
            Some(_) => None,
        };
        handle.update(move |st, _| sent_landed(st, &place, text, since, up, sent, again));
    });
    if spawned.is_err() {
        // The box is read-only while it sends, so it still holds what was to be sent.
        let held = find(st).map(|c| (c.place.clone(), c.draft.new_thread().text));
        if let Some((place, text)) = held {
            let none = attach::Uploads {
                at: since,
                ids: Vec::new(),
                failed: None,
            };
            let no = Some(Err(WriteError::NoAnswer));
            sent_landed(st, &place, text, since, none, no, again);
        }
    }
}

fn sent_landed(
    st: &mut State,
    place: &Place,
    text: String,
    since: i64,
    up: attach::Uploads,
    sent: Option<Result<(), WriteError>>,
    again: bool,
) {
    let Some(c) = find(st).filter(|c| c.place == *place) else {
        return left(st, place, text, since, up, sent);
    };
    c.sending = false;
    attach::uploaded(st, Target::NewThread, &up);
    let Some(c) = find(st) else {
        return;
    };
    match sent {
        // An upload failed: its chip says why and offers Retry.
        None => {}
        Some(Ok(())) => {
            c.draft = c.blank();
            keep(st);
            attach::sent(st, Target::NewThread, &up.all());
            load(st, None);
        }
        // Nothing answered: the thread may be stored. Read the list to see (D-298-1).
        Some(Err(WriteError::NoAnswer)) => {
            let unsure = Unsure {
                text,
                files: up.all(),
                since,
                read: None,
                check: Check::Reading,
            };
            c.unsure = Some(unsure.clone());
            let _ = crate::prefs::set(&mut st.prefs, &place.unsure_key(), &unsure);
            load(st, None);
        }
        // The write was refused for want of a session: sign in, then send it once more. What was
        // uploaded stays, so the second send uploads nothing twice.
        Some(Err(WriteError::SignIn)) if !again => {
            let place = place.clone();
            super::signin::refused(
                st,
                Box::new(move |st, signed| {
                    if signed {
                        send_as(st, true);
                    } else if let Some(c) = find(st).filter(|c| c.place == place) {
                        c.line = Some(WriteError::SignIn.line());
                    }
                }),
            );
        }
        Some(Err(e)) => {
            c.line = Some(e.line());
            attach::forget_ids(st, Target::NewThread);
        }
    }
}

/// A send landed after its channel was left: what it gave is recorded against the draft kept for
/// the box, so that opening the channel again neither sends it twice nor loses what an unanswered
/// send must read back.
fn left(
    st: &mut State,
    place: &Place,
    text: String,
    since: i64,
    up: attach::Uploads,
    sent: Option<Result<(), WriteError>>,
) {
    let draft = place.key();
    attach::uploaded_closed(st, &draft, &up);
    match sent {
        None => {}
        Some(Ok(())) => {
            // The draft is done with, unless it was edited since.
            let same = crate::prefs::get::<Saved>(&st.prefs, &draft)
                .is_none_or(|saved| Draft::restored(saved).new_thread().text == text);
            if same {
                let _ = st.prefs.remove(&draft);
            }
            attach::sent_closed(st, &draft, &up.all());
        }
        Some(Err(WriteError::NoAnswer)) => {
            let unsure = Unsure {
                text,
                files: up.all(),
                since,
                read: None,
                check: Check::Reading,
            };
            let _ = crate::prefs::set(&mut st.prefs, &place.unsure_key(), &unsure);
        }
        Some(Err(_)) => attach::forget_ids_closed(st, &draft),
    }
}

fn list(c: &Channel, k: &Kit, device: &Device) -> El {
    let nav = c.nav.as_ref();
    // Chat is at most 860 points wide, centred in the column (console-api.md, "The Mac's shell, from 900px").
    let mut rows = col().w_full().max_w(CHAT).grow(1.0).justify_end().pb(8.0).child(
        // The top of the list: once it is on screen, the page of older threads is read.
        el().key("channel-top").w_full().h(1.0).on_layout(
            |st: &mut State, [_, y, _, _]: [f32; 4]| {
                let shown = find(st)
                    .filter(|c| c.laid >= 2)
                    .and_then(|c| c.view)
                    .is_some_and(|[_, top, _, h]| y >= top - 1.0 && y <= top + h);
                // Its own move counts as a layout: the list's rect may not change again once it
                // has stuck to the bottom, and the top is reached by scrolling.
                if let Some(c) = find(st) {
                    c.laid = c.laid.saturating_add(1);
                }
                if shown {
                    top_shown(st);
                }
            },
        ),
    );
    if c.pull_busy {
        rows = rows.child(row().w_full().justify_center().py(8.0).child(
            rune_kit::Spinner::new().size(18.0).color(k.c.text_muted).build(k).key("channel-pull-spinner"),
        ));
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
                    .key("channel-empty"),
            )
        }
        Read::Ready => {
            let mut last = None;
            for item in direct::merged(&c.rows, &c.messages) {
                let d = day(item.at());
                if last.as_ref() != Some(&d) {
                    rows = rows.child(day_line(d.clone(), k));
                    last = Some(d);
                }
                rows = rows.child(match item {
                    direct::Item::Thread(r) => {
                        entry(r, c.whole.get(&r.id), &c.origin, nav, k, device.phone)
                    }
                    direct::Item::Message(p) => {
                        let newest = c.messages.last().is_some_and(|n| n.id == p.id);
                        let fold = c.threads.iter().find(|t| t.root == p.id);
                        // Messages are read only from a standing topic, so it is set.
                        let standing = c.standing.unwrap_or_default();
                        direct::message(p, fold, standing, newest, c, k, device.phone)
                    }
                });
            }
        }
    }
    let reach = Rc::clone(&c.reach);
    card::follow(
    col()
        .key("channel-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_center()
        .scroll(ScrollSpec::stick_bottom())
        .always_bounce_y(true)
        .on_scroll_offset(move |at: ScrollPos| reach.set(Some([at.offset[1], at.max[1]])))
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
    if device.phone {
        return out.child(super::phone_box::channel(c, chips, hooks, device, k));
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
    };
    out.children(chips)
        .child(mac_box::view(parts, device, k).key("compose"))
}

pub fn view(c: &Channel, k: &Kit, back: bool, device: &Device) -> El {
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
