//! Search state, opening, query scheduling, reads and picker actions.

use super::*;
use crate::ui;

/// A chip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Chip {
    Kind,
    In,
    From,
}

impl Chip {
    pub(super) fn name(self) -> &'static str {
        match self {
            Chip::Kind => "kind",
            Chip::In => "in",
            Chip::From => "from",
        }
    }

    pub(super) fn title(self) -> &'static str {
        match self {
            Chip::Kind => "Kind",
            Chip::In => "In",
            Chip::From => "From",
        }
    }
}

pub(crate) enum Read {
    /// No words yet, or too few to search.
    Idle,
    Loading,
    Ready,
    Failed,
    /// The console refused the words for their length: said so, with no Try again.
    TooLong,
    /// Sessions alone wanted a reader: offers Sign in.
    SignIn,
}

/// How the sessions' half of an All search went, beside the threads and tickets.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sessions {
    /// Read, or not asked.
    Ok,
    /// It wanted a reader.
    SignIn,
    /// It failed: a line says so and offers Retry.
    Failed,
}

pub(crate) struct Search {
    pub(super) origin: String,
    /// Tells this screen from another Search opened before or after it: an answer to a read of
    /// another one changes nothing.
    pub(super) uid: u64,
    pub(crate) edit: TextEdit,
    /// Each chip's value as the query gives it, with its label; `None` is Any.
    pub(crate) kind: Option<(String, String)>,
    pub(crate) place: Option<(String, String)>,
    pub(crate) from: Option<(String, String)>,
    /// The query the field and chips held at the last frame.
    pub(super) seen: Query,
    /// The field's text at the last frame, untrimmed: a space is a key too.
    pub(super) typed: String,
    /// When the query asks, once no key has come for [`QUIET`] seconds.
    pub(super) due: Option<f64>,
    /// The query the results are for.
    pub(super) asked: Query,
    /// Bumped by each ask: an answer to an older one is dropped.
    pub(super) seq: u64,
    pub(crate) read: Read,
    pub(crate) results: Vec<Found>,
    /// How many of the last `results` are session hits: the next page goes before them.
    pub(super) tail: usize,
    /// How the sessions' half of an All search went.
    pub(crate) sessions: Sessions,
    pub(super) next_before: Option<Value>,
    /// A read of the next page is out.
    pub(crate) more: bool,
    /// The read of the next page failed: a row says so and offers to try again.
    pub(crate) more_failed: bool,
    /// The channels and roles whose names hold the field's words; `None` before Home's read is
    /// in, and with too few words.
    pub(super) found: Option<Vec<named::Named>>,
    /// "Show all" was pressed for these words.
    pub(super) all_named: bool,
    /// The owner has made a choice in In or From.
    pub(super) chose_scope: bool,
    /// The row Up and Down stand on, the group's rows before the results; `None` is the field.
    pub(crate) sel: Option<usize>,
    /// The chip whose picker is open.
    pub(crate) picker: Option<Chip>,
}

impl Search {
    pub(crate) fn new(origin: String, uid: u64, place: Option<(String, String)>) -> Search {
        let mut edit = TextEdit::default();
        edit.focused = true;
        Search {
            origin,
            uid,
            edit,
            kind: None,
            place,
            from: None,
            seen: Query::default(),
            typed: String::new(),
            due: None,
            asked: Query::default(),
            seq: 0,
            read: Read::Idle,
            results: Vec::new(),
            tail: 0,
            sessions: Sessions::Ok,
            next_before: None,
            more: false,
            more_failed: false,
            found: None,
            all_named: false,
            chose_scope: false,
            sel: None,
            picker: None,
        }
    }

    pub(crate) fn query(&self) -> Query {
        let value = |c: &Option<(String, String)>| c.as_ref().map(|(v, _)| v.clone());
        let kind = value(&self.kind);
        let posts = narrows_posts(kind.as_deref());
        Query {
            words: self.edit.text.trim().to_owned(),
            place: value(&self.place).filter(|_| posts),
            from: value(&self.from).filter(|_| posts),
            kind,
        }
    }

    pub(super) fn chip(&mut self, chip: Chip) -> &mut Option<(String, String)> {
        match chip {
            Chip::Kind => &mut self.kind,
            Chip::In => &mut self.place,
            Chip::From => &mut self.from,
        }
    }

    /// Whether the chips ask for channels and roles alone.
    pub(super) fn places_alone(&self) -> bool {
        self.kind.as_ref().is_some_and(|(v, _)| v == named::KIND)
    }

    /// Whether the console's results are on screen.
    pub(super) fn lists_results(&self) -> bool {
        matches!(self.read, Read::Ready) && !self.places_alone()
    }

    /// The keys of the rows Up and Down walk: the group's, then the console's results.
    pub(super) fn rows(&self) -> Vec<String> {
        let mut out = self.group_keys();
        if self.lists_results() {
            out.extend(self.results.iter().map(row_key));
        }
        out
    }

    /// Makes `change` to the rows and keeps the selection on the row it stood on; a row that
    /// went leaves it at the same place in the list.
    pub(super) fn keeping(&mut self, change: impl FnOnce(&mut Search)) {
        let at = self
            .sel
            .and_then(|i| Some((i, self.rows().get(i)?.clone())));
        change(self);
        if let Some((i, key)) = at {
            let rows = self.rows();
            let moved = rows.iter().position(|r| *r == key);
            self.sel = moved.or((i < rows.len()).then_some(i));
        }
    }

    pub(super) fn label(&self, chip: Chip) -> Option<&str> {
        let held = match chip {
            Chip::Kind => &self.kind,
            Chip::In => &self.place,
            Chip::From => &self.from,
        };
        held.as_ref().map(|(_, l)| l.as_str())
    }

    /// Every role the nav names: those with a Direct row, then those with only a mark.
    pub(super) fn roles(nav: &Nav) -> Vec<&str> {
        let mut out: Vec<&str> = nav.direct.iter().map(|d| d.role.as_str()).collect();
        out.extend(
            nav.roles
                .keys()
                .map(String::as_str)
                .filter(|r| !out.contains(r))
                .collect::<Vec<_>>(),
        );
        out
    }

    /// A chip's choices after Any, as (value, label): what `nav`, Home's, holds now.
    pub(super) fn options(chip: Chip, nav: Option<&Nav>) -> Vec<(String, String)> {
        let mut out = Vec::new();
        match chip {
            Chip::Kind => {
                out.push(("topic".into(), "Conversations".into()));
                out.push(("ticket".into(), "Tickets".into()));
                out.push(("session".into(), "Sessions".into()));
                out.push((named::KIND.into(), "Channels and roles".into()));
            }
            Chip::In => {
                out.push(("general".into(), "General".into()));
                if let Some(nav) = nav {
                    // Every channel, hidden ones too, then every role's page.
                    out.extend(nav.works.iter().map(|w| (w.slug.clone(), w.name.clone())));
                    out.extend(
                        Search::roles(nav)
                            .into_iter()
                            .map(|r| (format!("role:{r}"), format!("{}'s page", home::name(r)))),
                    );
                }
            }
            Chip::From => {
                if let Some(nav) = nav {
                    out.extend(
                        Search::roles(nav)
                            .into_iter()
                            .map(|r| (r.to_owned(), home::name(r))),
                    );
                }
                out.push(("owner".into(), "You".into()));
            }
        }
        out
    }
}

/// Whether In and From apply with this Kind: they describe posts, so not with Sessions alone,
/// nor with channels and roles alone, and are not drawn then.
pub(super) fn narrows_posts(kind: Option<&str>) -> bool {
    !matches!(kind, Some("session" | named::KIND))
}

/// Search on the stack. At most one is open: opening it again replaces it.
pub(super) fn find(st: &mut State) -> Option<&mut Search> {
    let open = st.nav.entries().to_vec();
    st.screens
        .iter_mut()
        .filter(|(id, _)| open.contains(id))
        .find_map(|(_, s)| match s {
            Screen::Search(s) => Some(s),
            _ => None,
        })
}

/// The search open, read-only.
pub(super) fn shown(st: &State) -> Option<&Search> {
    st.open().find_map(|s| match s {
        Screen::Search(s) => Some(s),
        _ => None,
    })
}

/// The place the owner is on, as the In chip holds it: the channel or the role's page in the
/// main column, whether or not a thread or a role's sheet is open over it in the rail. `None` on Home and the
/// screens that are not a place.
pub(super) fn here(st: &State) -> Option<(String, String)> {
    let Screen::Channel(c) = st
        .open()
        .filter(|s| !matches!(s, Screen::Thread(_) | Screen::Sheet(_)))
        .last()?
    else {
        return None;
    };
    let (value, name) = match &c.place {
        channel::Place::Channel(topics::Channel::General, _) => ("general".to_owned(), None),
        channel::Place::Channel(topics::Channel::Work(slug), name) => {
            (slug.clone(), Some(name.clone()))
        }
        channel::Place::Role(role) => (format!("role:{role}"), None),
    };
    // The label the picker gives it, so the chip and the menu's check agree.
    let label = Search::options(Chip::In, home::nav_now(st))
        .into_iter()
        .find(|(v, _)| *v == value)
        .map(|(_, l)| l)
        .or(name)
        .unwrap_or_else(|| c.place.title());
    Some((value, label))
}

/// The search that is drawn: on top, or in the main column beside a thread, or the sheet opened
/// from it, in the rail. Under
/// 1100 points a thread on top covers it, and it is not drawn.
pub(super) fn drawn(st: &State) -> Option<&Search> {
    match st.top() {
        Screen::Search(s) => Some(s),
        Screen::Thread(_) | Screen::Sheet(_) if !ui::rail_covers(st) => shown(st),
        _ => None,
    }
}

/// Opens search: the bottom bar's tab, the left column's row and Command-K, with In set to the
/// channel or role's page it is opened from. Already open, it stays as it is, with the field in
/// focus. A thread over it that would cover it, under 1100 points, is closed; from 1100 the
/// thread stays in the rail.
pub(crate) fn open(st: &mut State) {
    let Some(origin) = st.kept() else {
        return;
    };
    if let Some(s) = find(st) {
        s.edit.focused = true;
    } else {
        let screen = match ui::places::last_search(st) {
            Some(Screen::Search(mut s)) => {
                s.edit.focused = true;
                Screen::Search(s)
            }
            _ => {
                let place = here(st);
                st.opened += 1;
                Screen::Search(Search::new(origin, st.opened, place))
            }
        };
        // Narrow, Search opens over the place it was opened from, so Back returns to it. Wide,
        // it takes the main column, as the other places do.
        if st.width.get() < WIDE {
            ui::push(st, screen);
        } else {
            ui::open_place(st, screen);
        }
    }
    ui::uncover_main(st);
}

/// Runs each frame: starts the quiet time when the words or a chip change, and asks when it
/// is over. Returns whether anything changed.
pub(in crate::ui) fn tick(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    if let Some(s) = find(st) {
        cap(s);
    }
    let mut changed = named::refresh(st);
    let Some(s) = find(st) else {
        return false;
    };
    let query = s.query();
    if s.edit.text != s.typed {
        s.typed = s.edit.text.clone();
        // A key that leaves the trimmed words as they were, a space, still starts the quiet
        // time again when an ask waits for it.
        if s.due.is_some() {
            s.due = Some(now + QUIET);
        }
    }
    if query != s.seen {
        if query.words != s.seen.words {
            s.all_named = false;
        }
        s.seen = query;
        s.due = Some(now + QUIET);
        // The words changed: no answer to an ask before this one is wanted now, so one that
        // arrives during the quiet time is dropped, and the row Up and Down stood on is gone.
        s.seq += 1;
        s.more = false;
        s.sel = None;
    }
    match s.due {
        Some(due) if now >= due => {
            s.due = None;
            ask(st);
            changed = true;
        }
        Some(due) => tx.wake_at(due),
        None => {}
    }
    changed
}

/// Holds the field to [`LONGEST`] bytes of UTF-8 (D-317-8). A character typed past the limit adds
/// nothing; a paste is cut at the last whole character within it.
pub(super) fn cap(s: &mut Search) {
    let edit = &mut s.edit;
    if edit.text.len() <= LONGEST {
        return;
    }
    if edit.text.chars().count() == s.typed.chars().count() + 1 && s.typed.len() <= LONGEST {
        // One character: put the field back as the last frame had it.
        let added = edit.text.len() - s.typed.len();
        edit.text = s.typed.clone();
        edit.set_caret(edit.focus.saturating_sub(added).min(edit.text.len()));
        return;
    }
    let mut end = LONGEST;
    while !edit.text.is_char_boundary(end) {
        end -= 1;
    }
    edit.text.truncate(end);
    edit.set_caret(end);
}

/// Asks for the first page of what the field and chips hold, unless it is what was asked last.
pub(super) fn ask(st: &mut State) {
    let Some(s) = find(st) else {
        return;
    };
    let query = s.seen.clone();
    // Failed, or Loading with its answer dropped when the words changed back, asks again.
    if query == s.asked && !matches!(s.read, Read::Failed | Read::Loading) {
        return;
    }
    s.asked = query.clone();
    s.seq += 1;
    s.more = false;
    s.more_failed = false;
    s.sessions = Sessions::Ok;
    s.tail = 0;
    // A selection among the channels and roles stands: they do not wait for the console.
    let group = s.group_keys().len();
    s.sel = s.sel.filter(|i| *i < group);
    s.next_before = None;
    if query.words.len() < SHORTEST || query.kind.as_deref() == Some(named::KIND) {
        s.read = Read::Idle;
        s.results.clear();
        return;
    }
    s.read = Read::Loading;
    let (uid, seq, origin) = (s.uid, s.seq, s.origin.clone());
    let work = move |fetch: &dyn crate::client::Fetch| ui::session::found(fetch, &origin, &query);
    let started = ui::run(st, work, move |st, answer, _| {
        landed(st, (uid, seq), false, answer)
    });
    if !started {
        landed(
            st,
            (uid, seq),
            false,
            Err(Failed::Read(ReadError::NoAnswer)),
        );
    }
}

/// Asks for the page after the last one, when there is one and no read of it is out.
pub(super) fn more(st: &mut State) {
    let Some(s) = find(st) else {
        return;
    };
    let Some(before) = s.next_before.clone() else {
        return;
    };
    if s.more || s.more_failed || !s.lists_results() {
        return;
    }
    s.more = true;
    let (uid, seq, origin, query) = (s.uid, s.seq, s.origin.clone(), s.asked.clone());
    let work = move |fetch: &dyn crate::client::Fetch| {
        search::get(fetch, &origin, &query, Some(&before)).map(|p| (p, Vec::new(), Sessions::Ok))
    };
    let started = ui::run(st, work, move |st, answer, _| {
        landed(st, (uid, seq), true, answer)
    });
    if !started && let Some(s) = find(st) {
        s.more = false;
        s.more_failed = true;
    }
}

/// An answer: dropped unless it answers the last ask of this Search screen. A next page is
/// added to the list.
pub(super) fn landed(
    st: &mut State,
    (uid, seq): (u64, u64),
    next: bool,
    answer: Result<(Page, Vec<Found>, Sessions), Failed>,
) {
    #[cfg(test)]
    {
        st.landed += 1;
    }
    let Some(s) = find(st).filter(|s| s.uid == uid && s.seq == seq) else {
        return;
    };
    match (answer, next) {
        (Ok((page, held, sessions)), false) => {
            s.sessions = sessions;
            s.results = page.results;
            s.tail = held.len();
            s.results.extend(held);
            s.next_before = page.next_before;
            s.read = Read::Ready;
        }
        (Ok((page, ..)), true) => {
            let at = s.results.len() - s.tail;
            s.results.splice(at..at, page.results);
            s.next_before = page.next_before;
            s.more = false;
        }
        // A next page that failed shows a row with Try again.
        (Err(_), true) => {
            s.more = false;
            s.more_failed = true;
        }
        (Err(Failed::TooLong), false) => s.read = Read::TooLong,
        (Err(Failed::SignIn), false) => s.read = Read::SignIn,
        (Err(_), false) => s.read = Read::Failed,
    }
}

/// Reads the sessions' half of the search again, for the words asked, and nothing else.
pub(super) fn retry_sessions(st: &mut State) {
    let Some(s) = find(st) else {
        return;
    };
    if s.sessions == Sessions::Ok {
        return;
    }
    let (uid, seq, origin, words) = (s.uid, s.seq, s.origin.clone(), s.asked.words.clone());
    let work = move |fetch: &dyn crate::client::Fetch| ui::session::hits(fetch, &origin, &words);
    ui::run(st, work, move |st, answer, _| {
        let Some(s) = find(st).filter(|s| s.uid == uid && s.seq == seq) else {
            return;
        };
        match answer {
            Ok(hits) => {
                s.tail += hits.len();
                s.results.extend(hits);
                s.sessions = Sessions::Ok;
            }
            Err(e) => s.sessions = ui::session::unread(&e),
        }
    });
}

pub(super) fn retry(st: &mut State) {
    if let Some(s) = find(st) {
        s.read = Read::Failed;
    }
    ask(st);
}

/// Try again on the row of a next page that failed.
pub(super) fn retry_more(st: &mut State) {
    if let Some(s) = find(st) {
        s.more_failed = false;
    }
    more(st);
}

/// Sets `chip` to `value`; Any, `None`, clears it. The picker closes.
pub(super) fn choose(st: &mut State, chip: Chip, value: Option<(String, String)>) {
    if let Some(s) = find(st) {
        s.picker = None;
        // A choice in In or From can take the group away with the query unchanged.
        s.keeping(|s| {
            *s.chip(chip) = value;
            s.chose_scope |= chip != Chip::Kind;
        });
    }
}

pub(super) fn close_picker(st: &mut State) {
    if let Some(s) = find(st) {
        s.picker = None;
    }
}

/// Escape closes the panel when it is drawn and no picker is open over it. A thread in the rail
/// stays open. Returns whether it closed it.
pub(in crate::ui) fn escape(st: &mut State) -> bool {
    if !drawn(st).is_some_and(|s| s.picker.is_none()) {
        return false;
    }
    if matches!(st.top(), Screen::Search(_)) {
        ui::back(st);
    } else {
        // The rail's thread is on top: close the place under it and keep the thread.
        let rail = *st.nav.top();
        drop(st.nav.pop_to_root());
        drop(st.nav.push_at(rail, st.clock));
        st.nav.settle();
        st.prune();
    }
    true
}
