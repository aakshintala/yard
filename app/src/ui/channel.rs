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
pub(crate) mod tests {
    use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};
    use serde_json::{Value, json};

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui_tests::{
        KEPT, MAC, PHONE, WIDE, compare, has, home_settled, kept, placeholder, press, read, rect,
        runtime, texts, until,
    };

    #[test]
    fn pulling_a_channel_starts_a_read_and_waits_for_it() {
        let fake = Arc::new(Fake::console());
        let mut page: Value = serde_json::from_str(&crate::fixtures::topics::page(
            crate::fixtures::topics::THREADS,
            "work=identities&order=started",
        )).unwrap();
        page["topics"] = json!([]);
        page["next_before"] = Value::Null;
        let path = "/api/topics?work=identities&state=any&order=started";
        fake.serve(path, page.to_string());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        fake.hold_reads(path);
        let before = fake.asked().len();
        crate::ui_tests::pull_down(&mut rt);
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
            if fake.blocked() > 0 {
                break;
            }
        }
        assert!(fake.blocked() > 0, "the gesture held its read within a few frames");
        assert!(fake.asked().len() > before, "the gesture starts a channel read before its timer");
        assert!(has(&rt, "channel-pull-spinner"));
        rt.update(|_, tx| tx.scroll_to_instant("channel-list", 0.0, 0.0));
        for _ in 0..3 { rt.frame(1.0 / 60.0); }
        let asked = fake.asked().len();
        crate::ui_tests::pull_down(&mut rt);
        for _ in 0..10 { rt.frame(1.0 / 60.0); }
        assert_eq!(fake.asked().len(), asked, "a second pull while busy starts no read");
        assert!(has(&rt, "channel-pull-spinner"), "the first read remains visibly busy");
        fake.release_reads();
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(c) if !c.pull_busy));
        assert!(!has(&rt, "channel-pull-spinner"));

        fake.fail_reads(path, Some(500));
        crate::ui_tests::pull_down(&mut rt);
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(c) if !c.pull_busy));
        assert!(!has(&rt, "channel-pull-spinner"));

        let rows_before = texts(&rt);
        rt.update(|_, tx| tx.scroll_to_instant("channel-list", 0.0, 0.0));
        for _ in 0..3 { rt.frame(1.0 / 60.0); }
        let asked_before_failure = fake.asked().len();
        fake.fail_reads(path, Some(500));
        crate::ui_tests::pull_down(&mut rt);
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(c) if !c.pull_busy));
        assert!(fake.asked().len() > asked_before_failure, "the failed pull issued a read");
        assert!(!has(&rt, "channel-pull-spinner"));
        assert_eq!(texts(&rt), rows_before, "a failed refresh keeps the channel content");
    }

    fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
        let mut rt = runtime(fake, kept(KEPT), size);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        rt
    }

    fn ready(st: &State) -> bool {
        matches!(st.top(), Screen::Channel(c) if !matches!(c.read, Read::Loading))
            || st.screens.iter().any(
                |(_, s)| matches!(s, Screen::Channel(c) if !matches!(c.read, Read::Loading)),
            )
    }

    /// Home, then the row keyed `row`, with its threads read.
    pub(crate) fn opened(fake: &Arc<Fake>, size: (f32, f32), row: &str) -> Runtime<State> {
        let mut rt = home(fake, size);
        crate::ui_tests::tap(&mut rt, row);
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        rt
    }

    pub(super) fn channel<T: 'static>(rt: &mut Runtime<State>, f: impl FnOnce(&Channel) -> T + 'static) -> T {
        read(rt, |st| {
            let c = st
                .screens
                .iter()
                .find_map(|(_, s)| match s {
                    Screen::Channel(c) => Some(c),
                    _ => None,
                })
                .expect("a channel is open");
            f(c)
        })
    }

    fn typed(rt: &mut Runtime<State>, s: &str) {
        for c in s.chars() {
            press(rt, Key::Text(c.to_string()));
        }
    }

    fn sent(fake: &Fake) -> Vec<Value> {
        fake.written()
            .into_iter()
            .filter(|(m, url, _)| *m == Method::Json && url == &format!("{KEPT}/api/topics"))
            .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
            .collect()
    }

    #[test]
    fn a_channel_draws_one_entry_per_thread_in_started_order() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        assert!(
            fake.asked().contains(&format!(
                "{KEPT}/api/topics?work=identities&state=any&order=started"
            )),
            "{:?}",
            fake.asked()
        );
        let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
        // Root id is the order they started in; 80's `at` is earlier, and is not sorted on.
        assert_eq!(ids, [10, 75, 80, 85]);
        for id in ids {
            assert!(has(&rt, &format!("entry-{id}")), "{id}");
        }
        // The owner owes in 10: the tag. 10 holds new replies: the bold line with its dot.
        assert!(has(&rt, "needs-you-10") && has(&rt, "new-10"));
        assert!(texts(&rt).contains(&"8 replies".to_owned()));
        assert!(texts(&rt).contains(&"29 Nov".to_owned()), "a line for the day");
        // No reply, no line.
        assert!(!has(&rt, "replies-85"));
        // The long root of 85 is cut with its "Show more", and the list, taller than its window
        // and stuck to the foot, cuts its first row at the top.
        assert!(channel(&mut rt, |c| c.rows.iter().any(|r| r.id == 85 && r.root_more)));
        assert!(has(&rt, "more-85"));
        assert!(rect(&rt, "entry-10")[1] < rect(&rt, "channel-list")[1],
            "the first row is cut by the list's top edge");
        // A row cut by the list's edge draws differently on the Mac and on Linux (the ink under
        // the cut), so both drawings are compared on the Mac alone. The structure holds on both.
        if cfg!(target_os = "macos") {
            compare(&mut rt, "channel-phone");
        } else {
            crate::access_tests::check(&mut rt, "channel-phone");
        }

        // Tall enough that no row is cut by the list's edge: the ink under a cut differs on the
        // Mac and on Linux, and this drawing is compared on both.
        let mut rt = opened(&fake, (WIDE.0, 1100.0), "channel-identities");
        assert!(has(&rt, "home") && has(&rt, "channel"));
        assert!(rect(&rt, "entry-10")[1] >= rect(&rt, "channel-list")[1], "no row is cut at the top");
        compare(&mut rt, "channel-1200");
    }

    #[test]
    fn a_channel_lists_threads_by_root_id_and_a_closed_one_keeps_its_place_with_no_done() {
        let fake = Arc::new(Fake::console());
        // Identities holds closed thread 80, which started between 75 and 85.
        let rt = &mut opened(&fake, PHONE, "channel-identities");
        let ids = channel(rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
        assert_eq!(ids, [10, 75, 80, 85]);
        let tops: Vec<f32> = ids.iter().map(|id| rect(rt, &format!("entry-{id}"))[1]).collect();
        assert!(tops.windows(2).all(|w| w[0] < w[1]), "drawn out of order: {tops:?}");
        assert!(!has(rt, "done-80"), "Done is drawn");
        // General holds closed Direct-looking threads too: none is tagged.
        let rt = &mut opened(&fake, PHONE, "channel-general");
        assert!(!has(rt, "done-102") && !has(rt, "done-104"), "Done is drawn");
    }

    #[test]
    fn a_closed_thread_is_drawn_as_any_other_with_its_tag_and_dot() {
        let fake = Arc::new(Fake::console());
        // Thread 80 is closed in the fixture; owed and unread, it is tagged and dotted.
        let mut body: Value =
            serde_json::from_str(&crate::fixtures::topics::page(
                crate::fixtures::topics::THREADS,
                "work=identities",
            ))
            .unwrap();
        for t in body["topics"].as_array_mut().unwrap() {
            if t["id"] == 80 {
                t["owes"] = json!(["owner"]);
                t["unread"] = json!(true);
            }
        }
        fake.serve(
            "/api/topics?work=identities&state=any&order=started",
            body.to_string(),
        );
        let rt = opened(&fake, PHONE, "channel-identities");
        assert!(!has(&rt, "done-80"));
        assert!(has(&rt, "needs-you-80") && has(&rt, "new-80"));
    }

    #[test]
    fn in_a_narrow_window_the_title_stays_put_when_the_counts_line_arrives() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, (800.0, 720.0));
        fake.hold_reads("/api/topics?work=identities&state=any&order=started");
        rt.click("channel-identities");
        rt.frame(1.0 / 60.0);
        let title = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .filter(|e| !e.exiting && e.text.as_deref() == Some("Identities"))
                .map(|e| e.rect)
                .next_back()
                .expect("the title")
        };
        let before = title(&rt);
        // The counts line's height is held with nothing drawn in it (D-1056-1).
        let blank = blank_line(&rt);
        assert!(!has(&rt, "channel-counts"));
        fake.release_reads();
        until(&mut rt, ready);
        assert!(has(&rt, "channel-counts"));
        assert_eq!(title(&rt), before, "the title moved when the counts line arrived");
        assert_eq!(rect(&rt, "channel-counts")[3], blank[3], "the held line is not the counts' height");
    }

    #[test]
    fn in_a_narrow_window_a_failed_read_keeps_the_counts_line_blank_and_shows_the_error() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, (800.0, 720.0));
        fake.serve("/api/topics?work=identities&state=any&order=started", "not json");
        rt.click("channel-identities");
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        assert!(channel(&mut rt, |c| matches!(c.read, Read::Failed)));
        assert!(!has(&rt, "channel-counts"));
        blank_line(&rt);
        let words = texts(&rt);
        assert!(words.contains(&"Could not read the threads".to_owned()), "{words:?}");
        for placeholder in ["-", "--", "—", "0", "0 threads"] {
            assert!(!words.contains(&placeholder.to_owned()), "{placeholder}");
        }
    }

    /// The blank line the header holds for the counts: one space, nothing else drawn in it.
    fn blank_line(rt: &Runtime<State>) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting && e.text.as_deref() == Some(" "))
            .map(|e| e.rect)
            .next_back()
            .expect("a blank line held for the counts")
    }

    #[test]
    fn the_header_counts_the_threads_and_those_that_need_you() {
        let fake = Arc::new(Fake::console());
        let rt = opened(&fake, PHONE, "channel-general");
        assert!(has(&rt, "channel-counts"));
        assert!(texts(&rt).contains(&"2 threads, 1 needs you".to_owned()), "{:?}", texts(&rt));
    }

    #[test]
    fn a_role_page_draws_its_direct_threads_and_its_box_names_the_role() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "role-coordinator");
        assert!(fake.asked().contains(&format!("{KEPT}/api/direct/coordinator")));
        // Its standing topic, 90, is the conversation: the reply after the root is a message.
        assert!(has(&rt, "message-91"));
        assert!(texts(&rt).contains(&"Coordinator".to_owned()));
        assert_eq!(channel(&mut rt, |c| c.draft.empty_text()), "Message Coordinator");
        // A message's row draws its swipe's hidden Reply a frame after the messages land, so
        // the drawing waits for them and one more frame, as direct_tests' `opened` does.
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| matches!(s, Screen::Channel(c) if !c.messages.is_empty()))
        });
        rt.frame(1.0 / 60.0);
        compare(&mut rt, "role-phone");
    }

    #[test]
    fn the_standing_topic_is_not_drawn_as_a_thread_with_a_reply_fold() {
        // The fixture's `standing` is 90, and topic 90 has one reply: the conversation itself.
        let fake = Arc::new(Fake::console());
        let rt = opened(&fake, PHONE, "role-coordinator");
        assert!(!has(&rt, "replies-90"), "the standing topic is drawn with an N-replies fold");
        assert!(!has(&rt, "entry-90"), "the standing topic is drawn as a thread entry");
    }

    #[test]
    fn the_box_has_no_role_control_and_no_chip() {
        let fake = Arc::new(Fake::console());
        let rt = opened(&fake, PHONE, "channel-identities");
        // On iPhone, Send shows once the box holds text (app.md, The box on iPhone).
        assert!(has(&rt, "compose-text") && !has(&rt, "compose-send"));
        assert!(!has(&rt, "compose-panel"));
        let words = texts(&rt);
        for gone in ["Roles", "Let triage choose", "Piece of work"] {
            assert!(!words.contains(&gone.to_owned()), "{gone}");
        }
        assert!(!words.contains(&"#identities ".to_owned()), "{words:?}");
    }

    #[test]
    fn a_press_on_an_entry_opens_its_thread() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        crate::ui_tests::tap(&mut rt, "entry-75");
        rt.frame(1.0 / 60.0);
        let thread = read(&mut rt, |st| match st.top() {
            Screen::Thread(t) => Some(t.id),
            _ => None,
        });
        assert_eq!(thread, Some(75));
        assert_eq!(read(&mut rt, State::depth), 3);
    }

    #[test]
    fn the_mac_new_thread_box_grows_to_forty_percent_of_the_window_then_scrolls() {
        let height = |size: (f32, f32), n: usize| {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, size, "channel-identities");
            rt.update(move |st, _| {
                if let Some(e) = draft(st) {
                    *e = TextEdit::new("line\n".repeat(n));
                }
            });
            for _ in 0..90 {
                rt.frame(1.0 / 60.0);
            }
            rect(&rt, "compose-text")[3]
        };
        let (eight, twenty, sixty) = (height(MAC, 8), height(MAC, 20), height(MAC, 60));
        assert!(twenty > eight + 20.0, "{eight} then {twenty}");
        assert!(sixty <= MAC.1 * 0.4 + 0.5 && sixty > MAC.1 * 0.4 - 20.0, "{sixty}");
        let taller = height((MAC.0, 1400.0), 60);
        assert!(taller <= 1400.0 * 0.4 + 0.5 && taller > sixty + 100.0, "{taller}");
    }

    /// A paste, by Command-Shift-V or by the field's own, is text even of one character: with
    /// the list open it closes it, and a pasted `@` opens none, so no name typed after it is a pick.
    #[test]
    fn a_paste_into_the_new_thread_box_is_never_part_of_a_name_typed_from_an_at() {
        for by_chord in [false, true] {
            let fake = Arc::new(Fake::console());
            let mut rt = opened(&fake, MAC, "channel-identities");
            let clip = rune::clipboard::memory();
            rt.use_clipboard(&clip);
            crate::ui_tests::tap(&mut rt, "compose-text");
            rt.frame(1.0 / 60.0);
            let paste = |rt: &mut Runtime<State>, text: &str| {
                match by_chord {
                    true => {
                        clip.set_content(ClipboardContent::new(text));
                        let mods = Mods { cmd: true, shift: true, ..Mods::default() };
                        rt.key(KeyEvent { key: Key::Text("v".into()), mods });
                    }
                    false => rt.paste_content(ClipboardContent::new(text)),
                }
                for _ in 0..4 {
                    rt.frame(1.0 / 60.0);
                }
            };
            let names = |rt: &mut Runtime<State>| channel(rt, |c| (c.draft.named().len(), c.draft.panel.is_some()));
            // `@`, a pasted `s`, then `urveyor ` typed.
            typed(&mut rt, "@");
            assert_eq!(names(&mut rt), (0, true));
            paste(&mut rt, "s");
            assert_eq!(names(&mut rt), (0, false), "the paste closes the list");
            typed(&mut rt, "urveyor ");
            assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "@surveyor ");
            assert_eq!(names(&mut rt), (0, false), "chord {by_chord}");
            // A pasted `@` opens no list: the name typed after it is text.
            rt.update(|st, _| {
                let e = draft(st).unwrap();
                let n = e.text.len();
                e.set_selection(0, n);
            });
            press(&mut rt, Key::Backspace);
            paste(&mut rt, "@");
            assert_eq!(names(&mut rt), (0, false), "a pasted @ opens no list");
            typed(&mut rt, "surveyor ");
            assert_eq!(names(&mut rt), (0, false), "chord {by_chord}");
        }
    }

    /// Return makes a new line in the iPhone new-thread box and starts no thread (t-1141).
    #[test]
    fn return_inserts_newline_in_the_phone_new_thread_box_and_sends_nothing() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        typed(&mut rt, "Hi");
        press(&mut rt, Key::Enter);
        rt.frame(1.0 / 60.0);
        let text = channel(&mut rt, |c| c.draft.text().to_owned());
        assert_eq!(text, "Hi\n", "Return made a new line");
        assert!(sent(&fake).is_empty(), "nothing was sent");
    }

    #[test]
    fn tab_picks_the_marked_role_in_the_mac_box_and_leaves_focus_where_it_is() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, "channel-identities");
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        typed(&mut rt, "@sur");
        assert!(has(&rt, "compose-panel") && has(&rt, "choice-surveyor"));
        press(&mut rt, Key::Tab);
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "compose-panel"));
        let text = channel(&mut rt, |c| c.draft.text().to_owned());
        assert_eq!(text, "@surveyor ");
        // Tab with the panel shut goes on to Send, as it does in plain text.
        typed(&mut rt, "look");
        press(&mut rt, Key::Tab);
        let on_send = crate::ui_tests::on_screen(&rt).iter().any(|e| e.focused && e.key.as_deref() == Some("compose-send"));
        assert!(on_send, "the next Tab moves to Send");
    }

    #[test]
    fn the_box_starts_a_thread_in_the_channel_naming_roles_by_at() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        typed(&mut rt, "@sur");
        assert!(has(&rt, "compose-panel") && has(&rt, "choice-surveyor"));
        assert!(!has(&rt, "choice-flywheel"), "letters narrow the panel");
        compare(&mut rt, "channel-panel-phone");
        crate::ui_tests::tap(&mut rt, "choice-surveyor");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "compose-panel"));
        typed(&mut rt, "can you look");
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Channel(c) if !c.sending && c.draft.text().is_empty())
        });
        assert_eq!(
            sent(&fake),
            [json!({
                "text": "@surveyor can you look",
                "work": "identities",
                "to": null,
                "tags": ["surveyor"],
                "files": [],
            })]
        );
    }

    #[test]
    fn the_box_on_a_role_page_starts_a_direct_thread() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "role-surveyor");
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        typed(&mut rt, "hello");
        // On iPhone Return makes a new line; Send sends (t-1141).
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(c) if !c.sending));
        assert_eq!(
            sent(&fake),
            [json!({
                "text": "hello",
                "work": null,
                "to": "surveyor",
                "tags": [],
                "files": [],
            })]
        );
    }

    #[test]
    fn hash_in_the_box_opens_the_channels_and_escape_closes_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-general");
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        typed(&mut rt, "#");
        assert!(has(&rt, "compose-panel") && has(&rt, "choice-general"));
        press(&mut rt, Key::Escape);
        assert!(!has(&rt, "compose-panel"));
    }

    #[test]
    fn a_refused_send_keeps_the_text_and_says_why() {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
        let mut rt = opened(&fake, PHONE, "channel-identities");
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        typed(&mut rt, "hi");
        crate::ui_tests::tap(&mut rt, "compose-send");
        // The sign-in sheet opens; Cancel gives the line (app.md, Sign-in).
        until(&mut rt, |st| st.signin.open);
        crate::ui_tests::tap(&mut rt, "signin-cancel");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(c) if c.line.is_some()));
        assert!(texts(&rt).contains(&"Not sent: sign in to Yard first".to_owned()));
        // yardd answered: the refusal is certain, so there is nothing to check and Send stays.
        assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert!(!channel(&mut rt, |c| c.checking()));
        assert_eq!(
            channel(&mut rt, |c| c.draft.text().to_owned()),
            "hi"
        );
    }

    /// `n` open threads in eval, ids 1 to `n`, a day apart, each unread.
    pub(super) fn many(n: i64) -> String {
        let first: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS)
            .unwrap()["topics"][0]
            .clone();
        let topics: Vec<Value> = (1..=n)
            .map(|i| {
                let mut t = first.clone();
                t["id"] = i.into();
                t["title"] = format!("Thread {i}").into();
                t["at"] = (1_796_000_000_000 + i * 3_600_000).into();
                t["replies"] = 1.into();
                t["owes"] = json!([]);
                t["unread"] = true.into();
                t
            })
            .collect();
        json!({ "topics": topics }).to_string()
    }

    #[test]
    fn older_threads_are_read_on_reaching_the_top() {
        let fake = Arc::new(Fake::console());
        let threads = many(35);
        // Both pages of this channel, in place of the console's fixture.
        fake.serve(
            "/api/topics?work=eval&state=any&order=started",
            crate::fixtures::topics::page(&threads, "work=eval"),
        );
        fake.serve(
            "/api/topics?work=eval&state=any&order=started&before=6",
            crate::fixtures::topics::page(&threads, "work=eval&before=6"),
        );
        let mut rt = opened(&fake, PHONE, "channel-eval");
        assert_eq!(channel(&mut rt, |c| c.rows.len()), 30);
        assert!(!fake.asked().iter().any(|u| u.ends_with("before=6")));
        // The owner scrolls up through the list: reaching the top asks for the older page.
        let start = std::time::Instant::now();
        while channel(&mut rt, |c| c.rows.len()) < 35 {
            rt.wheel(195.0, 400.0, 600.0);
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
            assert!(start.elapsed().as_secs() < 20, "the top was never reached");
        }
        assert!(fake.asked().iter().any(|u| u.ends_with("before=6")));
        let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
        assert_eq!(ids, (1..=35).collect::<Vec<u64>>());
    }

    /// 35 threads as `many` makes them, whose five oldest roots have the newest `at`: a clock
    /// that stepped back after they were made. Thread 1 needs the owner.
    fn stepped_back() -> String {
        let mut body: Value = serde_json::from_str(&many(35)).unwrap();
        for t in body["topics"].as_array_mut().unwrap() {
            let id = t["id"].as_i64().unwrap();
            if id <= 5 {
                t["at"] = (1_797_000_000_000 + id * 3_600_000).into();
            }
            if id == 1 {
                t["owes"] = json!(["owner"]);
            }
        }
        body.to_string()
    }

    fn serve_two_pages(fake: &Fake, threads: &str) {
        fake.serve(EVAL, crate::fixtures::topics::page(threads, "work=eval"));
        fake.serve(
            "/api/topics?work=eval&state=any&order=started&before=6",
            crate::fixtures::topics::page(threads, "work=eval&before=6"),
        );
    }

    #[test]
    fn an_older_page_goes_above_the_newest_by_root_id_whatever_its_at() {
        let fake = Arc::new(Fake::console());
        serve_two_pages(&fake, &stepped_back());
        let mut rt = opened(&fake, PHONE, "channel-eval");
        rt.update(|st, _| top_shown(st));
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
        });
        let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
        assert_eq!(ids, (1..=35).collect::<Vec<u64>>(), "by `at` the five oldest would be last");
        // A read again of the newest page keeps them where they are.
        rt.update(|st, _| {
            tick(st);
        });
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
        });
        let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
        assert_eq!(ids, (1..=35).collect::<Vec<u64>>());
    }

    #[test]
    fn the_header_counts_the_whole_channel_before_its_older_page_is_read() {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["works"][0]["open"] = 35.into();
        nav["works"][0]["needs_you"] = 1.into();
        fake.serve("/api/nav", nav.to_string());
        serve_two_pages(&fake, &stepped_back());
        let mut rt = opened(&fake, PHONE, "channel-eval");
        // Thread 1, the one that needs the owner, is on the page not yet read.
        assert_eq!(channel(&mut rt, |c| c.rows.len()), 30);
        assert!(texts(&rt).contains(&"35 threads, 1 needs you".to_owned()), "{:?}", texts(&rt));
        rt.update(|st, _| top_shown(st));
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
        });
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"35 threads, 1 needs you".to_owned()), "{:?}", texts(&rt));
    }

    #[test]
    fn the_button_steps_through_unseen_threads_in_the_order_they_are_drawn() {
        let fake = Arc::new(Fake::console());
        let mut body: Value = serde_json::from_str(&many(12)).unwrap();
        // The clock stepped back after thread 3: its `at` is the earliest, and it is not moved.
        body["topics"][2]["at"] = 1.into();
        fake.serve(EVAL, crate::fixtures::topics::page(&body.to_string(), "work=eval"));
        let mut rt = opened(&fake, PHONE, "channel-eval");
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
        }
        let drawn = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
        assert_eq!(drawn, (1..=12).collect::<Vec<u64>>());
        let unseen = channel(&mut rt, Channel::unseen);
        assert!(unseen.len() >= 2 && unseen.windows(2).all(|w| w[0] < w[1]), "{unseen:?}");
        crate::ui_tests::tap(&mut rt, "new-replies");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        assert_eq!(channel(&mut rt, |c| c.stepped), Some(unseen[0]));
    }

    /// The thread `text` as the owner's list would read it, started at `at`.
    fn started(id: i64, text: &str, at: i64) -> Value {
        let mut t: Value = serde_json::from_str::<Value>(crate::fixtures::topics::THREADS).unwrap()
            ["topics"][0]
            .clone();
        t["id"] = id.into();
        t["title"] = text.into();
        t["root_text"] = text.into();
        t["root_more"] = false.into();
        t["from"] = "owner".into();
        t["at"] = at.into();
        t["last_at"] = at.into();
        t["replies"] = 0.into();
        t["owes"] = json!([]);
        t["unread"] = false.into();
        t
    }

    pub(super) const EVAL: &str = "/api/topics?work=eval&state=any&order=started";

    fn serve_eval(fake: &Fake, rows: Vec<Value>) {
        let body = json!({ "topics": rows }).to_string();
        fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
    }

    /// Types `text` in the box of an open page and presses Send.
    fn compose_and_send(rt: &mut Runtime<State>, text: &str) {
        crate::ui_tests::tap(rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(rt, Key::End);
        typed(rt, text);
        crate::ui_tests::tap(rt, "compose-send");
    }

    fn eval_page(fake: &Arc<Fake>) -> Runtime<State> {
        serve_eval(fake, vec![]);
        opened(fake, PHONE, "channel-eval")
    }

    #[test]
    fn the_page_reads_again_every_ten_seconds_and_shows_a_reply_that_came() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        assert!(texts(&rt).contains(&"8 replies".to_owned()));
        // A reply to thread 10 arrives while the page is open.
        let mut body: Value = serde_json::from_str(&crate::fixtures::topics::page(
            crate::fixtures::topics::THREADS,
            "work=identities",
        ))
        .unwrap();
        for t in body["topics"].as_array_mut().unwrap() {
            if t["id"] == 10 {
                t["replies"] = 9.into();
            }
        }
        fake.serve(
            "/api/topics?work=identities&state=any&order=started",
            body.to_string(),
        );
        let reads = |f: &Fake| {
            f.asked()
                .iter()
                .filter(|u| u.contains("work=identities"))
                .count()
        };
        let before = reads(&fake);
        rt.frame(5.0);
        assert_eq!(reads(&fake), before, "not before ten seconds");
        rt.frame(5.5);
        until(&mut rt, |_| reads(&fake) > before);
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.rows.iter().any(|r| r.id == 10 && r.replies == 9))
            })
        });
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"9 replies".to_owned()));
    }

    #[test]
    fn a_read_that_found_nothing_new_changes_nothing_and_keeps_older_threads() {
        let fake = Arc::new(Fake::console());
        let threads = many(35);
        fake.serve(
            EVAL,
            crate::fixtures::topics::page(&threads, "work=eval"),
        );
        fake.serve(
            "/api/topics?work=eval&state=any&order=started&before=6",
            crate::fixtures::topics::page(&threads, "work=eval&before=6"),
        );
        let mut rt = opened(&fake, PHONE, "channel-eval");
        rt.update(|st, _| top_shown(st));
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
        });
        let laid = channel(&mut rt, |c| c.laid);
        rt.update(|st, _| {
            tick(st);
        });
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
        });
        assert_eq!(channel(&mut rt, |c| c.rows.len()), 35, "older threads stay");
        assert!(channel(&mut rt, |c| c.laid) >= laid, "not placed again");
        assert_eq!(channel(&mut rt, |c| c.next_before), None);
    }

    #[test]
    fn an_answer_to_a_read_before_the_send_does_not_hide_the_thread_it_started() {
        let fake = Arc::new(Fake::console());
        let mut rt = eval_page(&fake);
        let place = channel(&mut rt, |c| c.place.clone());
        // A read of the newest page starts; a thread is sent, and the page is read again; then
        // the first read lands, with the page as it was before the send.
        let old = channel(&mut rt, |c| c.round);
        let new = old + 1;
        rt.update(|st, _| find(st).unwrap().round = new);
        let sent = Page {
            topics: vec![
                serde_json::from_value(started(500, "hi", 1_900_000_000_000)).unwrap(),
            ],
            next_before: None,
            standing: None,
            unread: None,
            threads: vec![],
        };
        rt.update(|st, _| {
            landed(st, &place, None, new, Ok(sent.clone()), Proof::default());
            landed(st, &place, None, old, Ok(Page { topics: vec![], next_before: None, standing: None, unread: None, threads: vec![] }), Proof::default());
        });
        let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
        assert_eq!(ids, [500]);
    }

    fn pick_role(rt: &mut Runtime<State>, letters: &str, role: &str) {
        typed(rt, &format!("@{letters}"));
        crate::ui_tests::tap(rt, &format!("choice-{role}"));
        rt.frame(1.0 / 60.0);
    }

    fn copy_role(rt: &mut Runtime<State>, letters: &str, role: &str) {
        typed(rt, &format!("@{letters}"));
        crate::ui_tests::tap(rt, &format!("copy-{role}"));
        rt.frame(1.0 / 60.0);
    }

    /// Opens `row`, writes into its box with `write`, sends it, and gives what was sent.
    fn sends(row: &str, write: impl FnOnce(&mut Runtime<State>)) -> Value {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, row);
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        write(&mut rt);
        typed(&mut rt, "look");
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(c) if !c.sending));
        let mut all = sent(&fake);
        assert_eq!(all.len(), 1, "{all:?}");
        all.remove(0)
    }

    // "Where a new thread goes": the request sent for each row.

    #[test]
    fn a_piece_of_work_sends_work_with_tags_and_cc_and_no_to() {
        let body = sends("channel-identities", |rt| {
            pick_role(rt, "sur", "surveyor");
            copy_role(rt, "fly", "flywheel");
        });
        assert_eq!(
            body,
            json!({
                "text": "@surveyor cc @flywheel look",
                "work": "identities", "to": null, "tags": ["surveyor"],
                "files": [],
            })
        );
    }

    #[test]
    fn general_and_no_tagged_role_sends_only_cc() {
        let body = sends("channel-general", |rt| copy_role(rt, "fly", "flywheel"));
        assert_eq!(
            body,
            json!({
                "text": "cc @flywheel look",
                "work": null, "to": null, "tags": [], "files": [],
            })
        );
    }

    #[test]
    fn general_and_one_tagged_role_sends_to_that_role() {
        let body = sends("channel-general", |rt| pick_role(rt, "sur", "surveyor"));
        assert_eq!(
            body,
            json!({
                "text": "@surveyor look",
                "work": null, "to": "surveyor", "tags": [], "files": [],
            })
        );
    }

    #[test]
    fn one_tagged_role_and_a_copy_sends_to_and_cc() {
        let body = sends("role-surveyor", |rt| copy_role(rt, "fly", "flywheel"));
        assert_eq!(
            body,
            json!({
                "text": "cc @flywheel look",
                "work": null, "to": "surveyor", "tags": [], "files": [],
            })
        );
    }

    #[test]
    fn general_and_several_tagged_roles_sends_to_as_a_list() {
        let body = sends("channel-general", |rt| {
            pick_role(rt, "sur", "surveyor");
            pick_role(rt, "fly", "flywheel");
        });
        assert_eq!(
            body,
            json!({
                "text": "@surveyor @flywheel look",
                "work": null, "to": ["surveyor", "flywheel"], "tags": [], "files": [],
            })
        );
    }

    #[test]
    fn each_box_starts_empty_with_its_places_empty_text() {
        let fake = Arc::new(Fake::console());
        let places = [
            ("channel-identities", "New thread in #identities"),
            ("channel-general", "New thread in General"),
            ("role-surveyor", "Message Surveyor"),
        ];
        for (row, empty_text) in places {
            let mut rt = opened(&fake, PHONE, row);
            assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
            assert_eq!(placeholder(&rt, "compose-text").as_deref(), Some(empty_text));
            // An empty box has no message to send.
            crate::ui_tests::tap(&mut rt, "compose-text");
            rt.frame(1.0 / 60.0);
            press(&mut rt, Key::Enter);
            crate::ui_tests::tap(&mut rt, "compose-send");
            rt.frame(1.0 / 60.0);
            assert!(!channel(&mut rt, |c| c.sending));
        }
        assert!(sent(&fake).is_empty(), "{:?}", sent(&fake));
    }

    #[test]
    fn an_empty_addressed_channel_box_sends_to_that_channel() {
        let body = sends("channel-identities", |_| {});
        assert_eq!(
            body,
            json!({
                "text": "look",
                "work": "identities", "to": null, "tags": [], "files": [],
            })
        );
    }

    #[test]
    fn copy_is_reached_by_tab_and_pressed_by_space() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        rt.set_full_keyboard_access(true);
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        typed(&mut rt, "@sur");
        assert!(has(&rt, "copy-surveyor"));
        let mut reached = false;
        for _ in 0..8 {
            press(&mut rt, Key::Tab);
            let on = crate::ui_tests::on_screen(&rt).into_iter().find(|e| e.focused).and_then(|e| e.key);
            if on.as_deref() == Some("copy-surveyor") {
                reached = true;
                break;
            }
        }
        assert!(reached, "Tab never reached Copy");
        // A focused button is pressed by Space.
        press(&mut rt, Key::Text(" ".into()));
        rt.frame(1.0 / 60.0);
        assert_eq!(
            channel(&mut rt, |c| c.draft.text().to_owned()),
            "cc @surveyor "
        );
    }

    #[test]
    fn a_draft_is_kept_with_its_picks_after_leaving_the_page_and_after_a_relaunch() {
        let fake = Arc::new(Fake::console());
        let dir = std::env::temp_dir().join(format!("yard-draft-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = rune::prefs::Prefs::at(&file);
        prefs.set("origin", KEPT).unwrap();
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        crate::ui_tests::tap(&mut rt, "channel-identities");
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        pick_role(&mut rt, "sur", "surveyor");
        typed(&mut rt, "not yet");
        let want = |c: &Channel| (c.draft.text().to_owned(), c.draft.new_thread());
        let before = channel(&mut rt, want);
        assert_eq!(before.0, "@surveyor not yet");

        // Leaving the page and coming back.
        crate::ui_tests::tap(&mut rt, "back");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "channel"));
        crate::ui_tests::tap(&mut rt, "channel-identities");
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        assert_eq!(channel(&mut rt, want), before);
        assert_eq!(before.1.tags, ["surveyor"]);
        assert_eq!(before.1.work.as_deref(), Some("identities"));

        // Another place keeps its own.
        crate::ui_tests::tap(&mut rt, "back");
        rt.frame(1.0 / 60.0);
        crate::ui_tests::tap(&mut rt, "channel-general");
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
        drop(rt);

        // A new launch.
        let mut rt = runtime(&fake, rune::prefs::Prefs::at(&file), PHONE);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        crate::ui_tests::tap(&mut rt, "channel-identities");
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        assert_eq!(channel(&mut rt, want), before);
        std::fs::remove_dir_all(&dir).ok();
    }

    // A send that got no answer (D-298-1).

    /// The stamp of a stored row that must count as made by the send: year 2096, later than any
    /// `since` the app takes. A constant, not the clock plus a margin, so how long the test
    /// takes, or the clock moving, cannot put the row before the send.
    const AFTER_THE_SEND: i64 = 4_000_000_000_000;

    /// Sends "hi" from the eval page with the answer to the write lost.
    fn lost_send(stored: bool, list: Vec<Value>) -> (Arc<Fake>, Runtime<State>) {
        let fake = Arc::new(Fake::console());
        let mut rt = eval_page(&fake);
        fake.lose_writes(stored);
        if stored {
            let body = json!({ "topics": list }).to_string();
            fake.after_write("POST /api/topics", EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        } else {
            serve_eval(&fake, list);
        }
        compose_and_send(&mut rt, "hi");
        (fake, rt)
    }

    fn settled(st: &State) -> bool {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if !c.sending && !c.checking())
        })
    }

    #[test]
    fn a_send_lost_after_yardd_stored_it_clears_the_draft_and_shows_one_post() {
        let (fake, mut rt) = lost_send(true, vec![started(500, "hi", AFTER_THE_SEND)]);
        until(&mut rt, |st| {
            settled(st)
                && st.screens.iter().any(|(_, s)| {
                    matches!(s, Screen::Channel(c) if c.rows.iter().any(|r| r.id == 500))
                })
        });
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
        assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert_eq!(channel(&mut rt, |c| c.rows.len()), 1);
        assert_eq!(sent(&fake).len(), 1, "nothing is sent again");
    }

    #[test]
    fn a_send_lost_before_yardd_stored_it_keeps_the_draft_under_a_line_and_sends_again_on_a_press() {
        let (fake, mut rt) = lost_send(false, vec![]);
        until(&mut rt, settled);
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi");
        assert!(sent(&fake).is_empty());
        // Send is offered again, and only a press sends.
        fake.answer_writes(200, r#"{"ok":true}"#);
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, settled);
        assert_eq!(sent(&fake).len(), 1);
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
        assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
    }

    #[test]
    fn an_identical_post_from_before_the_send_does_not_count() {
        let (_fake, mut rt) = lost_send(false, vec![started(400, "hi", 1_000_000_000_000)]);
        until(&mut rt, settled);
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi");
    }

    /// A lost send of `long` (over 600 bytes), stored or not, whose list row is cut at 600 bytes
    /// and whose thread's root says `root`.
    fn lost_long(long: &str, root: &str) -> Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut rt = eval_page(&fake);
        fake.lose_writes(true);
        let full = long.to_owned();
        let mut row = started(500, &full, AFTER_THE_SEND);
        row["root_text"] = full[..600].into();
        row["root_more"] = true.into();
        let body = json!({ "topics": [row] }).to_string();
        fake.after_write("POST /api/topics", EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let mut thread: Value = serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
        thread["id"] = 500.into();
        thread["posts"][0]["text"] = root.into();
        fake.serve("/api/topics/500", thread.to_string());
        compose_and_send(&mut rt, long);
        rt
    }

    #[test]
    fn a_cut_row_whose_whole_text_is_the_drafts_counts_as_sent() {
        let long = "a".repeat(700);
        let mut rt = lost_long(&long, &long);
        until(&mut rt, settled);
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
        assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
    }

    #[test]
    fn a_post_with_the_same_first_600_bytes_but_another_end_is_not_the_send() {
        let long = "a".repeat(700);
        let other = format!("{}b", "a".repeat(699));
        let mut rt = lost_long(&long, &other);
        until(&mut rt, settled);
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), long);
    }

    #[test]
    fn a_read_back_that_fails_keeps_the_draft_without_send_and_tries_on_the_next_refresh() {
        let fake = Arc::new(Fake::console());
        let mut rt = eval_page(&fake);
        fake.fall_silent();
        compose_and_send(&mut rt, "hi");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if !c.sending && c.fresh.is_none() && c.unsure.is_some())
            })
        });
        assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
        assert!(channel(&mut rt, |c| c.checking()), "Send is not offered");
        // iPhone's Send is an arrow: held, it is dimmed rather than saying "Checking".
        assert!(crate::ui_tests::on_screen(&rt).iter().any(|e| e.key.as_deref() == Some("compose-send") && e.disabled));
        crate::ui_tests::tap(&mut rt, "compose-send");
        rt.frame(1.0 / 60.0);
        assert!(!channel(&mut rt, |c| c.sending), "a press does nothing");
        // yardd answers again; the next refresh reads back.
        fake.come_back();
        rt.update(|st, _| {
            tick(st);
        });
        until(&mut rt, settled);
        assert!(!channel(&mut rt, |c| c.checking()), "Send is offered again");
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi");
        assert!(sent(&fake).is_empty(), "nothing is sent without a press");
    }

    // Files on a new thread, and where a drop goes (ticket 21; Amendment D-320-1).

    fn png() -> Vec<u8> {
        crate::pictures::tests::picture(4, 4, false, ::image::ImageFormat::Png)
    }

    /// A file of 100 bytes on disk, in a folder of its own.
    fn on_disk(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yard-drop-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.txt");
        std::fs::write(&path, [7_u8; 100]).unwrap();
        path
    }

    fn centre(rt: &Runtime<State>, key: &str) -> (f32, f32) {
        let [x, y, w, h] = crate::ui_tests::rect(rt, key);
        (x + w / 2.0, y + h / 2.0)
    }

    /// Drops `path` on the middle of the element keyed `key`.
    fn drop_on(rt: &mut Runtime<State>, path: &std::path::Path, key: &str) {
        let at = centre(rt, key);
        drop_at(rt, path, at);
    }

    fn drop_at(rt: &mut Runtime<State>, path: &std::path::Path, at: (f32, f32)) {
        rt.drop_files(vec![path.to_owned()], Some(at));
        // A drop lands on the frame after the one that aims it.
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// How many files the channel's box and thread 10's reply box hold.
    fn held(rt: &mut Runtime<State>) -> (usize, usize) {
        let mut out = (0, 0);
        rt.update(|st, _| {
            out.0 = files(st).map_or(0, |(_, l)| l.len());
            out.1 = super::super::thread::files(st, 10).map_or(0, |(_, l)| l.len());
        });
        out
    }

    fn open_thread_10(rt: &mut Runtime<State>) {
        rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(rt, |st| matches!(st.top(), Screen::Thread(_)));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn a_new_thread_with_a_pasted_image_uploads_it_on_send_then_starts_with_its_id() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        let image = rune::ClipboardImage::from_png(png()).unwrap();
        rt.paste_content(rune::ClipboardContent::new("").with_image(image));
        rt.frame(1.0 / 60.0);
        assert_eq!(crate::ui::attach::thumb::named(&rt, 0).as_deref(), Some("Image, pasted-1.png"));
        assert!(fake.uploads().is_empty(), "nothing goes until Send");
        typed(&mut rt, "look");
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(c) if !c.sending));
        assert_eq!(fake.uploads().len(), 1);
        assert_eq!(fake.uploads()[0].1, "pasted-1.png");
        let all = sent(&fake);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0]["files"], json!([101]));
        assert_eq!(held(&mut rt), (0, 0), "the file leaves the draft once sent");
    }

    #[test]
    fn a_drop_goes_to_the_box_under_it_else_the_open_thread_s_else_the_channel_s() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, "channel-identities");
        let path = on_disk("wide");
        // Only the channel's box is on screen: a drop anywhere goes to it.
        drop_on(&mut rt, &path, "home");
        assert_eq!(held(&mut rt), (1, 0));
        // With a thread open beside it, a drop on no box goes to the thread's, even with the
        // channel's box focused.
        open_thread_10(&mut rt);
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        drop_on(&mut rt, &path, "home");
        assert_eq!(held(&mut rt), (1, 1));
        // On a box, it goes to that box.
        drop_on(&mut rt, &path, "compose-foot");
        assert_eq!(held(&mut rt), (2, 1));
        drop_on(&mut rt, &path, "reply-box");
        assert_eq!(held(&mut rt), (2, 2));
        assert!(fake.uploads().is_empty(), "nothing goes until Send");
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn on_the_phone_a_drop_goes_to_the_screen_on_top() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        let path = on_disk("phone");
        open_thread_10(&mut rt);
        drop_at(&mut rt, &path, (195.0, 300.0));
        assert_eq!(held(&mut rt), (0, 1));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }

    #[test]
    fn a_drop_with_no_box_on_screen_attaches_nothing_and_says_so_for_four_seconds() {
        let fake = Arc::new(Fake::console());
        let mut rt = home(&fake, PHONE);
        let path = on_disk("home");
        drop_at(&mut rt, &path, (195.0, 300.0));
        assert!(texts(&rt).contains(&attach::NO_BOX.to_owned()));
        rt.frame(3.9);
        assert!(has(&rt, "notice"));
        rt.frame(0.2);
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "notice"));
        std::fs::remove_dir_all(path.parent().unwrap()).ok();
    }


    #[test]
    fn pasted_files_attach_up_to_ten_and_the_rest_are_refused_with_a_notice() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        let dir = on_disk("paste").parent().unwrap().to_owned();
        let paths: Vec<_> = (1..=12)
            .map(|i| {
                let p = dir.join(format!("f{i}.txt"));
                std::fs::write(&p, b"x").unwrap();
                p
            })
            .collect();
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        rt.paste_content(rune::ClipboardContent::new("").with_files(paths));
        rt.frame(1.0 / 60.0);
        assert_eq!(held(&mut rt), (10, 0));
        assert!(texts(&rt).contains(&"At most 10 files go on a post.".to_owned()));
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "", "no path is typed");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A new thread "hi" with a pasted image, sent from the eval page while the upload is held
    /// half sent, and the channel left before the upload ends.
    fn left_while_sending(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = eval_page(fake);
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::End);
        let image = rune::ClipboardImage::from_png(png()).unwrap();
        rt.paste_content(rune::ClipboardContent::new("").with_image(image));
        rt.frame(1.0 / 60.0);
        typed(&mut rt, "hi");
        fake.hold_uploads();
        crate::ui_tests::tap(&mut rt, "compose-send");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.files.first().is_some_and(|a| matches!(a.up(), attach::Up::Going(n) if n > 0)))
            })
        });
        crate::ui_tests::tap(&mut rt, "back");
        until(&mut rt, |st| matches!(st.top(), Screen::Home(_)));
        rt
    }

    #[test]
    fn a_thread_that_went_while_its_channel_was_closed_leaves_no_draft_to_send_again() {
        let fake = Arc::new(Fake::console());
        let mut rt = left_while_sending(&fake);
        fake.release_uploads();
        until(&mut rt, |st| crate::prefs::get::<Value>(&st.prefs, &attach::key("draft:work:eval")).is_none());
        assert_eq!(sent(&fake).len(), 1);
        assert_eq!(read(&mut rt, |st| crate::prefs::get::<Value>(&st.prefs, "draft:work:eval")), None);
        crate::ui_tests::tap(&mut rt, "channel-eval");
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        assert_eq!(held(&mut rt), (0, 0), "the file left with the post");
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
    }

    #[test]
    fn a_thread_with_no_answer_while_its_channel_was_closed_is_read_back_when_it_opens() {
        let fake = Arc::new(Fake::console());
        let at = now_ms() + 60_000;
        serve_eval(&fake, vec![]);
        let body = json!({ "topics": [started(500, "hi", at)] }).to_string();
        fake.lose_writes(true);
        fake.after_write("POST /api/topics", EVAL, crate::fixtures::topics::page(&body, "work=eval"));
        let mut rt = left_while_sending(&fake);
        fake.release_uploads();
        until(&mut rt, |st| crate::prefs::get::<Value>(&st.prefs, "unsure:draft:work:eval").is_some());
        assert_eq!(
            read(&mut rt, |st| crate::prefs::get::<Value>(&st.prefs, &attach::key("draft:work:eval")).unwrap()[0]["id"].clone()),
            json!(101),
            "the id of the upload is kept with its file"
        );
        crate::ui_tests::tap(&mut rt, "channel-eval");
        rt.frame(1.0 / 60.0);
        until(&mut rt, |st| {
            ready(st) && settled(st) && crate::prefs::get::<Value>(&st.prefs, "unsure:draft:work:eval").is_none()
        });
        assert_eq!(held(&mut rt), (0, 0), "it was there: the file left the draft");
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
        assert_eq!(sent(&fake).len(), 1, "nothing is sent again");
    }

    /// t-1255: while a pop slides, the leaving channel is drawn but off the stack, and Rune calls
    /// the focused box's edit hook as focus moves to the screen below. The hook must not assume
    /// its channel is open.
    #[test]
    fn the_box_edit_hook_survives_its_channel_sliding_off_the_stack() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, "channel-identities");
        // The tests' stack finishes a pop at once; the app's slides.
        rt.update(|st, _| st.nav.set_transition_duration(rune_kit::shell::DEFAULT_TRANSITION_SECS));
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        rt.update(|st, _| crate::ui::back(st));
        for _ in 0..40 {
            rt.frame(1.0 / 60.0);
        }
    }

    /// t-1255: the box's edit hook gives nothing, and does not panic, with no channel open.
    #[test]
    fn the_box_edit_hook_is_none_with_no_channel_open() {
        let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
        assert!(edit(&mut rt.state).is_none());
    }
}
