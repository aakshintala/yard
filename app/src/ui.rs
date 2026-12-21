//! The app's screens: the list of them, the stack of open ones, and the choice of which to draw.
//! Each screen is a file of its own under `src/ui/`. The About sheet opens over any of them, and
//! Home shows the warning that the profile ends (D-295-1).
//!
//! The stack is on Rune's `NavigationStack`: `push` opens a screen over the one drawn, `back`
//! returns to the one that opened it, and the edge swipe pops one. Under 900 points wide one screen
//! is drawn; from 900, Home's left column, the main column and the rail for a thread (`open_place`,
//! `open_thread`).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use rune::credentials::Credentials;
use rune::prefs::Prefs;
use rune::{
    App, AppHandle, AppSpec, Cx, El, Key, KeyEvent, LocalTime, TextEdit, Tx, WindowPlacement, col,
    el, row, text,
};
use rune_kit::shell::{DEFAULT_TRANSITION_SECS, NavigationPage};
use rune_kit::{Button, Checkbox, Dialog, Kit, NavigationStack, NavigationStackState, StageZoom};

use crate::bundle::{self, Info};
use crate::client::{Fetch, Http, ReadError};
use crate::flags::Flags;
use crate::platform::{self, Passkey};
use crate::profile::{self, Profile};

/// The list of screens. Each line is `Variant: module`, where `src/ui/<module>.rs` holds
/// `pub struct Variant` and `pub fn view(&Variant, &Kit, back: bool, &Device) -> El`; `back` is true when a
/// screen is under it on the stack. A new screen adds one line here.
macro_rules! screens {
    ($($variant:ident: $module:ident),* $(,)?) => {
        $(pub mod $module;)*

        // The stack holds few screens; their size does not matter.
        #[allow(clippy::large_enum_variant)]
        pub enum Screen {
            $($variant($module::$variant),)*
        }

        fn draw(screen: &Screen, k: &Kit, back: bool, device: &Device) -> El {
            match screen {
                $(Screen::$variant(s) => $module::view(s, k, back, device),)*
            }
        }

        /// The screen's name, as the report on how the app last ended names the one in front.
        fn name(screen: &Screen) -> &'static str {
            match screen {
                $(Screen::$variant(_) => stringify!($variant),)*
            }
        }
    };
}

screens! {
    Act: act,
    Channel: channel,
    Field: field,
    Hidden: hidden,
    Home: home,
    Image: image,
    Needs: needs,
    NewChannel: new_channel,
    NoPost: no_post,
    Notifications: notifications,
    Passkey: passkey,
    Picture: picture,
    Report: report,
    Reports: reports,
    Search: search,
    Section: section,
    Session: session,
    Setting: setting,
    Settings: settings,
    Sheet: sheet,
    Shelf: shelf,
    Stub: stub,
    System: system,
    Thread: thread,
    Ticket: ticket,
    TextSize: text_size,
    TicketSheet: ticket_sheet,
    Tickets: tickets,
}

pub mod answers;
pub mod attach;
pub mod bar;
pub mod card;
pub mod cards;
pub mod compose;
mod emoji;
pub mod enrol;
mod hide;
pub mod icons;
mod last;
mod lines;
pub mod links;
pub mod mac;
mod mac_box;
pub mod mark;
mod measure;
mod moved;
mod new_thread;
mod notify;
mod owner_cards;
mod pause;
mod phone_box;
mod places;
mod post_actions;
mod pull;
pub mod rich;
mod rounds;
pub mod signin;
pub mod split;
mod system_page;

#[cfg(test)]
mod find_lint_tests;
#[cfg(test)]
mod foot_tests;
#[cfg(test)]
mod inbox_tests;
#[cfg(test)]
mod places_tests;
#[cfg(test)]
pub(crate) mod system_tests;

/// The app's identifier: where its settings are kept.
pub const APP_ID: &str = "dev.yard.app";
/// The settings key of the kept origin.
const ORIGIN: &str = "origin";
/// From this width the window is the left column, the main column and the rail (Amendment
/// 2026-12-06 (10)); under it, one screen at a time with the bottom bar.
pub const WIDE: f32 = 900.0;

/// What the app knows of the device it runs on.
#[derive(Clone)]
pub struct Device {
    /// The iPhone, where the number keyboard is used; About opens from the version at the foot
    /// of Settings on both, and on the Mac from the app's menu too.
    pub phone: bool,
    /// The profile the app was installed with.
    pub profile: Profile,
    /// The version and commit the app's bundle records.
    pub info: Info,
    /// The clock, in milliseconds since 1970 UTC.
    pub now: fn() -> i64,
    /// The time zone its days are read in.
    pub zone: profile::Zone,
    /// The size of the window inside its safe area, in points, as it was last drawn.
    pub pane: [f32; 2],
    /// Points the window's own controls take at the leading edge of its top, as last drawn: the
    /// Mac's close, minimise and zoom buttons. 0 on the iPhone.
    pub controls: f32,
    /// Points at the top of the window that its controls take, as last drawn: the band the
    /// full-size image keeps its own controls below. 0 on the iPhone.
    pub band: f32,
    /// The last write to the app's settings failed: what they keep lasts only until the app
    /// quits (D-605-1). Set from the state when drawn.
    pub unsaved: bool,
    /// iPhone's box: which is focused and whose + menu is open (`phone_box`). Set when drawn.
    pub boxed: phone_box::Focus,
    /// The app's own text size, in percent of the device's (`text_size`): the device's first step
    /// in `State::device`, which Actual size goes back to, and the step drawn once drawn.
    pub text_size: u32,
    /// The Mac box's formatting row is shown (`mac_box`). Set from the state when drawn.
    pub formatting: bool,
    /// Home's New thread menu is open (`new_thread`). Set from the state when drawn.
    pub new_thread: bool,
    /// The pane is drawn as a card, with the line under its header (`card`). `None` under 900
    /// points and on the iPhone, and on a screen drawn outside the Mac's shell. Set by `wide`.
    pub card: Option<card::Card>,
    /// The system asks for reduced motion: the full-size image fades as a drag closes it rather
    /// than following the finger (t-1168). Set when drawn.
    pub reduced_motion: bool,
}

impl Device {
    /// This device: its platform and the profile in the app's own bundle.
    pub fn this() -> Device {
        Device {
            phone: cfg!(target_os = "ios"),
            profile: profile::embedded(),
            info: bundle::embedded(),
            now: profile::now_ms,
            zone: profile::local,
            pane: [0.0, 0.0],
            controls: 0.0,
            band: 0.0,
            unsaved: false,
            boxed: phone_box::Focus::default(),
            text_size: text_size::first(cfg!(target_os = "ios")),
            formatting: true,
            new_thread: false,
            card: None,
            reduced_motion: false,
        }
    }
}

pub struct State {
    fetch: Arc<dyn Fetch>,
    prefs: Prefs,
    /// Lands the answer of a read made off the UI thread. `None` only in a `--snap` run.
    handle: Option<AppHandle<State>>,
    pub(crate) device: Device,
    /// The About sheet is open.
    pub about: bool,
    /// A channel's More menu is open (`hide.rs`).
    channel_more: bool,
    /// Home's New thread menu of places is open (`new_thread.rs`).
    new_thread: bool,
    /// A shelf item's ⋯ menu and the "Put on shelf" picker (`shelf.rs`).
    shelf: shelf::Open,
    /// The thread whose Move menu is open (`thread/bar/moving.rs`).
    thread_move: Option<u64>,
    /// A thread's rail, open as a panel or in its ⋯ sheet (`thread/rail.rs`).
    rail: thread::rail::Open,
    /// The thread, by its screen's id on the stack, that Expand draws over its channel.
    solo: Option<u64>,
    /// The works whose Hide or Show is out or being checked: one write at a time for each, so a
    /// late answer can not undo the owner's last press (`hide.rs`).
    hiding: Vec<String>,
    /// Bumped by every read; an answer to an older one changes nothing.
    attempt: u64,
    /// Bumped by every read of Settings; only the newest lands.
    settings_read: u64,
    /// The newest read of Settings that has landed; lets a test wait for one.
    #[cfg(test)]
    pub settings_landed: u64,
    /// Reads whose answer has arrived, stale or not; lets a test wait for one.
    #[cfg(test)]
    pub landed: u32,
    /// Answers of `run` applied on the UI thread; lets a test wait for the answer it asked for.
    #[cfg(test)]
    pub(crate) ran: u32,
    /// The open screens, by id, the one drawn last on top. Rune's stack holds the ids; a screen
    /// it has popped stays here until its slide out is over.
    nav: NavigationStackState<u64>,
    screens: Vec<(u64, Screen)>,
    next: u64,
    /// The frame clock, in seconds, at the last frame.
    clock: f64,
    /// When Home reads again by itself.
    due: Option<f64>,
    /// Where pictures are kept between launches, by their hash.
    pictures: Option<PathBuf>,
    /// Where how the last launch ended is kept, to send once the session is back (`ended`).
    ended: Option<PathBuf>,
    /// The hashes of the pictures asked for and not failed: each is asked for once.
    asked: HashSet<String>,
    /// Pictures whose load has ended, drawn or not; lets a test wait for one.
    #[cfg(test)]
    pub tried: u32,
    /// Bumped by each thread opened: tells one screen of a thread from the next of the same one.
    opened: u64,
    /// When the thread on top reads again by itself: every [`thread::EVERY`] seconds.
    thread_due: Option<f64>,
    /// What an edit lands in when its thread has closed under it.
    spare: TextEdit,
    /// What a date picker's edit lands in when its thread has closed under it.
    spare_date: rune_kit::DateFieldState,
    /// The same for a date-and-time picker's edit.
    spare_moment: rune_kit::DateTimeFieldState,
    /// Replies on their way, by the origin and thread they go to: the number of the send, so a
    /// screen of that thread opened before its answer holds Send (`thread::send`).
    going: HashMap<(String, u64), u64>,
    /// Bumped by each reply sent.
    sends: u64,
    /// Signs in: the device's passkey, or a fake under test.
    pub(crate) passkey: Arc<dyn Passkey>,
    /// Where the session's token is kept: the Keychain, or memory under test.
    pub(crate) keychain: Credentials,
    /// The sign-in sheet.
    pub(crate) signin: signin::SignIn,
    pub(crate) enrol: enrol::Enrol,
    /// What a gesture lands in when its image has closed under it.
    spare_zoom: StageZoom,
    /// The swipe Needs you's rows bind to while no Needs you is drawn.
    spare_swipe: rune_kit::SwipeState<u64>,
    /// Needs you's Dismiss writes: kept here so a write outlives the screen that sent it.
    dismissals: needs::Writes,
    /// Where files attached to drafts are copied between launches.
    attached: Option<PathBuf>,
    /// A line over the window, and the clock when it goes.
    notice: Option<(String, f64)>,
    /// The built-in console host, while the moved-console notice offers it (`moved`).
    pub(crate) moved: Option<String>,
    /// This device's notifications: the permission and the address sent.
    notify: notify::Status,
    /// iPhone's box that is focused, drawn as a card with the tab bar hidden (`phone_box`).
    boxed: Option<attach::Target>,
    /// The element the screen just opened focuses, with the stack's focus generation it opened
    /// at (see [`focus_opened`]).
    opened_focus: Option<(u64, &'static str)>,
    /// iPhone's box whose + menu is open.
    plus: Option<attach::Target>,
    /// The Mac box's formatting row is shown, kept on the device (`mac_box`).
    formatting: bool,
    /// The Mac box's link popover, while open: the box it edits and its fields.
    link: Option<(attach::Target, rich::LinkForm)>,
    /// Where the Mac box's caret was last drawn, in window points: the link popover opens there.
    link_at: Cell<Option<[f32; 4]>>,
    /// The width the screens were last drawn in, inside the safe area: whether a thread in the
    /// rail covers the main column ([`split::Widths::beside`]) is a question of it.
    width: Cell<f32>,
    /// The left column's and the thread's widths kept on the device (`split`).
    widths: split::Widths,
    /// The line under the header of the main card and of the side card, kept here so each holds
    /// across the views drawn between two frames (`card`).
    cards: [card::Card; 2],
    /// The place in the main column and the thread each place keeps (`places`).
    places: places::Places,
    /// What the menu's commands could run on when it was last set (`mac::sync`).
    menu: Option<mac::Enabled>,
    /// The window is closed and the app runs on: Home reads all the same, for the Dock count.
    closed: bool,
    /// The window is off screen: minimised or hidden on the Mac, the app in the background on
    /// iPhone. A post drawn meanwhile is not seen (app.md, Direct).
    pub(crate) hidden: bool,
    /// The app is not in front: another app is active on the Mac, or iPhone's app is inactive.
    pub(crate) behind: bool,
    /// The count on the Dock icon.
    badge: Option<u32>,
    /// The window's place, kept when it closes.
    placed: Option<WindowPlacement>,
    /// The last write to the app's settings failed; the value stays in memory for this run.
    unsaved: bool,
    /// A post's actions and a thread's ⋯ (`post_actions.rs`, `thread/menu.rs`).
    acts: post_actions::Acts,
    /// The app's own text size, in percent of the device's, kept on the device (`text_size`).
    pub(crate) text_size: u32,
    /// A sign-in keeps its token in the Keychain; not in a `--data-dir` copy, which writes no
    /// credential.
    pub(crate) keep_session: bool,
    /// The state `--measure-state` puts the window in (`measure.rs`).
    measure: Option<measure::Run>,
    /// The last System and Tickets reads that landed, drawn when either opens again (`last`).
    last: last::Last,
}

/// A stack holding `root` alone. Under test a push and a pop finish at once, so a test sees
/// one screen; in the app they slide.
fn stack(root: u64) -> NavigationStackState<u64> {
    let secs = if cfg!(test) {
        0.0
    } else {
        DEFAULT_TRANSITION_SECS
    };
    NavigationStackState::new(root).with_transition_duration(secs)
}

impl State {
    /// The field when no origin is kept, else Home with the kept origin, unchecked.
    pub fn new(
        fetch: Arc<dyn Fetch>,
        prefs: Prefs,
        device: Device,
        handle: Option<AppHandle<State>>,
    ) -> State {
        let kept = crate::prefs::get::<String>(&prefs, ORIGIN);
        let moved = moved::check(kept.as_deref(), device.info.console_host.as_deref());
        let screen = match kept {
            Some(origin) => Screen::Home(home::Home::loading(origin)),
            None => Screen::Field(field::Field::new("")),
        };
        mark::forget();
        let keychain = if cfg!(test) {
            Credentials::memory()
        } else {
            Credentials::system()
        };
        image::forget(handle.as_ref());
        attach::thumb::start(attach::dir(prefs.path()));
        State {
            passkey: platform::passkey(handle.as_ref()),
            keychain,
            signin: signin::SignIn::default(),
            enrol: enrol::Enrol::default(),
            pictures: crate::pictures::dir(prefs.path()),
            ended: crate::ended::dir(prefs.path()),
            attached: attach::dir(prefs.path()),
            notice: None,
            moved,
            notify: notify::Status::default(),
            boxed: None,
            opened_focus: None,
            plus: None,
            formatting: mac_box::kept(&prefs),
            link: None,
            link_at: Cell::new(None),
            width: Cell::new(0.0),
            menu: None,
            closed: false,
            hidden: false,
            behind: false,
            badge: None,
            placed: None,
            unsaved: false,
            keep_session: true,
            measure: None,
            last: last::Last::default(),
            spare_zoom: StageZoom::default(),
            spare_swipe: Default::default(),
            dismissals: Default::default(),
            asked: HashSet::new(),
            #[cfg(test)]
            tried: 0,
            fetch,
            widths: split::Widths::kept(&prefs),
            cards: [card::Card::new("main-rule"), card::Card::new("side-rule")],
            places: places::Places::default(),
            text_size: text_size::kept(&prefs, device.text_size),
            prefs,
            handle,
            device,
            about: false,
            channel_more: false,
            new_thread: false,
            shelf: shelf::Open::default(),
            thread_move: None,
            rail: thread::rail::Open::default(),
            solo: None,
            hiding: Vec::new(),
            attempt: 0,
            settings_read: 0,
            #[cfg(test)]
            settings_landed: 0,
            #[cfg(test)]
            landed: 0,
            #[cfg(test)]
            ran: 0,
            nav: stack(0),
            screens: vec![(0, screen)],
            next: 1,
            clock: 0.0,
            due: None,
            opened: 0,
            thread_due: None,
            spare: TextEdit::default(),
            spare_date: rune_kit::DateFieldState::empty(),
            spare_moment: rune_kit::DateTimeFieldState::empty(),
            going: HashMap::new(),
            sends: 0,
            acts: post_actions::Acts::new(),
        }
    }

    /// When Home reads again by itself.
    #[cfg(test)]
    pub fn due(&self) -> Option<f64> {
        self.due
    }

    /// The phone's box raised as the card, if any.
    #[cfg(test)]
    pub fn boxed(&self) -> Option<attach::Target> {
        self.boxed
    }

    /// The origin kept from the last address that passed.
    pub fn kept(&self) -> Option<String> {
        crate::prefs::get(&self.prefs, ORIGIN)
    }

    fn screen(&self, id: u64) -> &Screen {
        &self
            .screens
            .iter()
            // find-ok: push adds a screen with its id and prune drops only ids off the stack.
            .find(|(i, _)| *i == id)
            .expect("every id on the stack has its screen")
            .1
    }

    /// The screen drawn.
    pub fn top(&self) -> &Screen {
        self.screen(*self.nav.top())
    }

    pub fn top_mut(&mut self) -> &mut Screen {
        let id = *self.nav.top();
        &mut self
            .screens
            .iter_mut()
            // find-ok: push adds a screen with its id and prune drops only ids off the stack.
            .find(|(i, _)| *i == id)
            .expect("every id on the stack has its screen")
            .1
    }

    /// How many screens are open.
    pub fn depth(&self) -> usize {
        self.nav.depth()
    }

    /// Every open screen, the bottom one first.
    fn open(&self) -> impl Iterator<Item = &Screen> {
        self.nav.entries().iter().map(|id| self.screen(*id))
    }

    /// Drops the screens Rune's stack no longer holds or draws.
    fn prune(&mut self) {
        let leaving = match self.nav.phase() {
            rune_kit::shell::NavigationPhase::Popping { removed, .. } => Some(*removed),
            _ => None,
        };
        let entries = self.nav.entries().to_vec();
        self.screens
            .retain(|(i, _)| entries.contains(i) || leaving == Some(*i));
        if !self
            .screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Image(_)))
        {
            image::drop_full();
        }
    }
}

/// Opens `screen` over the one drawn; [`back`] returns to it.
pub fn push(st: &mut State, screen: Screen) {
    // Any screen pushed from Home drops an Inbox tap still waiting on Home's read.
    home::cancel_inbox(st);
    let id = st.next;
    st.next += 1;
    st.screens.push((id, screen));
    drop(st.nav.push_at(id, st.clock));
}

/// Focuses `key` on the screen just opened. Under 900 points Rune's stack moves focus onto each
/// page it opens and drops a focus asked for before that, so the page names `key` as the one it
/// focuses (`initial_focus`), for this opening only: a return to it later leaves focus as the
/// stack puts it.
pub fn focus_opened(st: &mut State, tx: &mut Tx, key: &'static str, ring: bool) {
    st.opened_focus = Some((st.nav.focus_generation(), key));
    tx.focus_when_shown(key, ring);
}

/// Closes the screen drawn and returns to the one that opened it, or on a wide window with a
/// place alone in the main column, to the place left before it (`places`). Does nothing at the
/// bottom.
pub fn back(st: &mut State) {
    if !places::back(st) {
        drop(st.nav.pop_at(st.clock));
        places::returned(st);
    }
}

/// Closes every screen and opens `screen` alone, with nothing to go back to.
pub fn reset(st: &mut State, screen: Screen) {
    let id = st.next;
    st.next += 1;
    st.screens = vec![(id, screen)];
    st.nav = stack(id);
    places::forget(st);
}

/// Whether a thread on top of the stack is drawn over the main column, as on a window too
/// narrow for it beside ([`split::Widths::beside`]), or alone, as under [`WIDE`].
fn rail_covers(st: &State) -> bool {
    rail(st.top()) && (!st.widths.beside(st.width.get()) || solo(st))
}

/// The thread on top was expanded by its Expand, so it covers its channel though it fits
/// beside it. A screen pushed again has a new id, so closing the thread ends it.
fn solo(st: &State) -> bool {
    matches!(st.screens.last(), Some((id, Screen::Thread(_))) if st.solo == Some(*id))
}

/// Expand and Collapse thread: the top screen, if it is the thread `id`, covers its channel or
/// goes back beside it.
pub(in crate::ui) fn expand(st: &mut State, id: u64, on: bool) {
    if let Some((at, Screen::Thread(t))) = st.screens.last()
        && t.id == id
    {
        st.solo = on.then_some(*at);
    }
}

/// The second card's width beside the Tickets list, at first (console-api.md, "Two cards").
const CARD: f32 = 560.0;
/// The Tickets list keeps this much beside the card while the card is wider than `CARD_MIN`
/// (console-api.md, "Two cards"); under that the card holds at `CARD_MIN` and the list takes
/// what is left, as it folds by its own width. A ticket never covers its list from 900 points
/// (Tickets, "A press"); only a thread covers its channel.
const LIST_MIN: f32 = 320.0;
const CARD_MIN: f32 = 460.0;

/// The second card's width when the left column leaves `room` points for the list's card, the
/// second card and the room around both (`CARD_GAP` twice): `CARD` at first, narrowing as the
/// window does so the list keeps `LIST_MIN`, and never under `CARD_MIN`.
fn card_width(room: f32) -> f32 {
    CARD.min(room - LIST_MIN - 2.0 * CARD_GAP).max(CARD_MIN)
}

/// Whether `screen` is a ticket in the second card beside the Tickets list.
fn ticket_card(screen: &Screen) -> bool {
    matches!(screen, Screen::Ticket(t) if t.card())
}

/// Whether `screen` is a thread: on a wide window it opens in the rail.
fn thread(screen: &Screen) -> bool {
    matches!(screen, Screen::Thread(_))
}

/// Whether `screen` opens in the rail on a wide window: a thread, a report beside Reports'
/// list (app.md, "Reports"), or a channel's shelf (app.md, "The shelf").
fn rail(screen: &Screen) -> bool {
    matches!(
        screen,
        Screen::Thread(_) | Screen::Report(_) | Screen::Shelf(_)
    )
}

/// Opens a place picked on Home: a channel, a role's page, Needs you or System. On a narrow
/// window Home is at the bottom, so this is a push. On a wide one the place replaces the one in
/// the main column. A move to another place closes an open thread and keeps it for the place
/// left; choosing the place already there, or Search or Settings over it, keeps the thread in
/// the rail, and a place gone back to opens its kept thread again (`places`, app.md On the Mac).
pub fn open_place(st: &mut State, screen: Screen) {
    // Any place opened from Home drops an Inbox tap still waiting on Home's read.
    home::cancel_inbox(st);
    home::keep_place(st, &screen);
    let view = channel::view_of(st);
    let to = places::Spot::of(&screen);
    // Whether a place was over Home before `leave` took the thread, or the place, off the stack.
    let alone = st.depth() == 1;
    let moved = places::leave(st, &screen);
    if alone {
        push(st, screen);
        return places::arrive(st, to);
    }
    let rail = match places::carried(st) {
        Some(id) => Some(id),
        None => (!moved && thread(st.top())).then(|| *st.nav.top()),
    };
    drop(st.nav.pop_to_root());
    let id = st.next;
    st.next += 1;
    st.screens.push((id, screen));
    drop(st.nav.push_at(id, st.clock));
    if let Some(rail) = rail {
        drop(st.nav.push_at(rail, st.clock));
    }
    st.nav.settle();
    st.prune();
    places::arrive(st, to);
    if let Some(view) = view {
        channel::set_view(st, view);
    }
}

/// Opens a thread, a report or a shelf: in place of one already open, else over what is drawn.
/// A thread opened from a shelf goes over it, so closing the thread brings the shelf back.
pub fn open_thread(st: &mut State, screen: Screen) {
    home::cancel_inbox(st);
    let over_shelf = matches!(st.top(), Screen::Shelf(_)) && !matches!(screen, Screen::Shelf(_));
    if rail(st.top()) && !over_shelf {
        let id = st.next;
        st.next += 1;
        st.screens.push((id, screen));
        st.nav.replace(id);
        st.prune();
    } else {
        push(st, screen);
    }
}

/// The window went off screen or came back.
pub(crate) fn shown(st: &mut State, visible: bool, tx: &mut Tx) {
    if cfg!(target_os = "macos") {
        mac::shown(st, visible, tx);
    }
    st.hidden = !visible;
    crate::ended::front(visible);
    if visible {
        signin::forward(st);
        notify::refresh(st);
        home::foreground(st);
    }
    channel::direct::check(st);
}

/// The app went behind another, or came to the front.
fn front(st: &mut State, focused: bool, _: &mut Tx) {
    st.behind = !focused;
    if focused {
        signin::forward(st);
        notify::refresh(st);
        home::foreground(st);
    }
    channel::direct::check(st);
}

/// Runs at the start of each frame: ends a slide that is over, and starts Home's reads when
/// they are due or pulled for.
fn poll(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    st.clock = now;
    let mut changed = st.nav.poll(now);
    if let Some((_, due)) = st.nav.phase().due() {
        tx.wake_at(due);
    }
    let held = st.screens.len();
    st.prune();
    changed |= st.screens.len() != held;
    changed |= thread::reveal(st, tx);
    changed |= places::tick(st, tx);
    changed |= thread::fade(st, now);
    changed |= image::tick(st, now, tx);
    changed |= system::reveal(st, tx);
    changed |= answers::reveal(st, tx);
    changed |= search::tick(st, now, tx);
    changed |= channel::dwell(st, now, tx);
    changed |= channel::seek(st, tx);
    changed |= needs::tick(st, now, tx);
    changed |= measure::step(st, now, tx);
    crate::ended::tick(name(st.top()));
    mac::sync(st);
    changed |= shelf::sync(st);
    if home::pulled(st) {
        changed |= home::pull_read(st);
    }
    if home::inbox_pulled(st) {
        changed |= home::pull_inbox_read(st);
    }
    changed |= home::title_moved(st);
    changed |= channel::pulled(st);
    changed |= thread::pulled(st);
    changed |= needs::pulled(st);
    changed |= home::open_kept(st);
    match st.due {
        Some(due) if now >= due => {
            // With no Home to read for (the address screen), the deadline still moves on.
            st.due = Some(now + home::EVERY);
            changed |= home::tick(st);
            changed |= channel::tick(st);
            changed |= system::tick(st);
            changed |= answers::tick(st);
            changed |= ticket::tick(st);
            changed |= session::tick(st);
            changed |= reports::tick(st);
            changed |= tickets::tick(st);
        }
        None => st.due = Some(now + home::EVERY),
        Some(_) => {}
    }
    // The thread on top reads on a quicker schedule than the lists, and one under another
    // screen reads nothing until it is on top again (console-api.md, Refresh).
    if thread::uncover(st) {
        st.thread_due = Some(now + thread::EVERY);
        changed = true;
    }
    if thread(st.top()) {
        match st.thread_due {
            Some(due) if now >= due => {
                st.thread_due = Some(now + thread::EVERY);
                changed |= thread::tick(st);
            }
            None => st.thread_due = Some(now + thread::EVERY),
            Some(_) => {}
        }
        if let Some(due) = st.thread_due {
            tx.wake_at(due);
        }
    } else {
        st.thread_due = None;
    }
    if let Some(due) = st.due {
        tx.wake_at(due);
    }
    match &st.notice {
        Some((_, until)) if now >= *until => {
            st.notice = None;
            changed = true;
        }
        Some((_, until)) => tx.wake_at(*until),
        None => {}
    }
    changed
}

/// `at` on the device's clock. Under test it is UTC, so a kept drawing is the same in every
/// zone.
pub(crate) fn local(at: i64) -> LocalTime {
    if cfg!(test) {
        LocalTime::at_offset(at, 0)
    } else {
        LocalTime::at(at)
    }
}

/// A row's time, "2 Dec 12:10", in the device's zone.
pub(crate) fn when(at: i64) -> String {
    crate::time::format_local(local(at))
}

/// A text that is cut with "…" to one line at the device's own text size with the app's first
/// step, and wraps at a larger one, so large text loses no words.
pub(crate) trait Fit {
    fn fit(self, k: &Kit) -> Self;
}

impl Fit for El {
    fn fit(self, k: &Kit) -> Self {
        if text_size::larger_than_plain(k) {
            self.wrap()
        } else {
            self.truncate()
        }
    }
}

/// A button reading `label`, made by `make`, with the label free to wrap: a long label at a large
/// text size grows the button taller instead of running past the screen's side.
pub(crate) fn wrapping(label: String, k: &Kit, make: impl FnOnce(Button) -> Button) -> El {
    make(Button::new(label.clone()))
        .label_with(move |font, ink| text(label).font(font).color(ink).wrap().min_w(0.0))
        .build(k)
        .h_fit()
        .min_h(k.text_size(24.0))
        .min_w(0.0)
        .shrink()
}

/// A checkbox whose label wraps: the kit's label stays on one line, which runs past a phone's
/// side at a large text size. The box keeps `label` as its name; the words are drawn only, as a
/// child of the checkbox's own press target, so pressing them toggles it as pressing the box does.
pub(crate) fn check(c: Checkbox, label: String, k: &Kit) -> El {
    let words = text(label.clone())
        .font(k.ty.text_small.lh(k.text_size(24.0)))
        .color(k.c.std_text)
        .wrap()
        .min_w(0.0)
        .shrink()
        .a11y_hidden();
    c.label(label)
        .hide_label()
        .build(k)
        .w_full()
        .gap(12.0)
        .child(words)
}

/// Runs `work` off the UI thread and lands what it gives with `done`. Returns false when it
/// could not start (a `--snap` run, or no thread to run on), and then nothing lands. A read in it
/// answered 401 `sign_in` opens the sign-in sheet (`signin::read_refused`).
fn run<T: Send + 'static>(
    st: &mut State,
    work: impl FnOnce(&dyn Fetch) -> T + Send + 'static,
    done: impl FnOnce(&mut State, T, &mut Tx) + Send + 'static,
) -> bool {
    let Some(handle) = st.handle.clone() else {
        return false;
    };
    let fetch = Arc::clone(&st.fetch);
    let signed = signin::signed(st);
    rune::task::spawn("read", move || {
        let watch = signin::Watch::new(&*fetch);
        let answer = work(&watch);
        let refused = watch.refused();
        handle.update(move |st, tx| {
            done(st, answer, tx);
            if refused {
                signin::read_refused(st, signed);
            }
            #[cfg(test)]
            {
                st.ran += 1;
            }
        });
        #[cfg(test)]
        posted::bump();
    })
    .is_ok()
}

/// Opens the About sheet: from the app's menu on the Mac, from the version at the foot of
/// Settings, and from Home's warning.
pub fn open_about(st: &mut State) {
    st.about = true;
}

/// Makes a read off the UI thread with `get`, given the origin, and lands the answer with
/// `done`, unless another read has started since. A 401 `sign_in` opens the sign-in sheet, as
/// it does for a write (`signin::read_refused`).
fn read<T: Send + 'static>(
    st: &mut State,
    origin: String,
    get: impl FnOnce(&dyn Fetch, &str) -> Result<T, ReadError> + Send + 'static,
    done: fn(&mut State, String, Result<T, ReadError>),
) {
    st.attempt += 1;
    let attempt = st.attempt;
    let Some(handle) = st.handle.clone() else {
        return;
    };
    let fetch = Arc::clone(&st.fetch);
    let work_origin = origin.clone();
    let signed = signin::signed(st);
    let spawned = rune::task::spawn("read", move || {
        let watch = signin::Watch::new(&*fetch);
        let answer = get(&watch, &work_origin);
        let refused = watch.refused();
        handle.update(move |st, _| {
            #[cfg(test)]
            {
                st.landed += 1;
            }
            // A read another has superseded lands nothing and asks nothing.
            if st.attempt == attempt {
                done(st, work_origin, answer);
                if refused {
                    signin::read_refused(st, signed);
                }
            }
        });
        #[cfg(test)]
        posted::bump();
    });
    if spawned.is_err() {
        done(st, origin, Err(ReadError::NoAnswer));
    }
}

/// Makes one more read of the pass `read` started (the attempt now), off the UI thread, and
/// lands it with `done` (`None` when it failed) unless a newer pass has started: the parts of
/// one pass go at once and each lands on its own (t-1189).
fn part<T: Send + 'static>(
    st: &mut State,
    origin: String,
    get: impl FnOnce(&dyn Fetch, &str) -> Result<T, ReadError> + Send + 'static,
    done: fn(&mut State, Option<T>),
) {
    let attempt = st.attempt;
    let Some(handle) = st.handle.clone() else {
        return done(st, None);
    };
    let fetch = Arc::clone(&st.fetch);
    let signed = signin::signed(st);
    let spawned = rune::task::spawn("read", move || {
        let watch = signin::Watch::new(&*fetch);
        let answer = get(&watch, &origin).ok();
        let refused = watch.refused();
        handle.update(move |st, _| {
            if st.attempt == attempt {
                done(st, answer);
                if refused {
                    signin::read_refused(st, signed);
                }
            }
        });
        #[cfg(test)]
        posted::bump();
    });
    if spawned.is_err() {
        done(st, None);
    }
}

/// The About sheet: the app's version, the commit it was built from, and the day its profile
/// ends.
fn about_sheet(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let line = |s: String, key: &str| text(s).font(k.ty.ui).color(k.c.text_base).wrap().key(key);
    let mut body = col().gap(8.0).px(16.0).pb(16.0).child(line(
        format!("Version {}", st.device.info.version),
        "about-version",
    ));
    body = body.child(line(
        format!(
            "Commit {}",
            st.device.info.commit.as_deref().unwrap_or("not recorded")
        ),
        "about-commit",
    ));
    if let Some(p) = profile::about_line(st.device.profile, (st.device.now)(), st.device.zone) {
        body = body.child(line(p, "about-profile"));
    }
    Dialog::new("about", "About Yard")
        .open(st.about)
        .width(width.min(360.0) - 32.0)
        .fit()
        .child(body)
        .on_close(|st: &mut State| st.about = false)
        .build(k, layer);
}

/// The height of the Mac's title bar band, which holds the window's close, minimise and zoom
/// buttons where the content runs under the title bar (Rune's default `Chrome`).
const TITLE_BAND: f32 = 28.0;

/// The room at the top of the window that the window's own controls take on the Mac: the
/// larger of the title bar band where they sit over the content, the titlebar Rune draws, and
/// the full-screen menu bar while it is revealed. 0 on the iPhone.
fn controls_band(st: &State, cx: &Cx<State>) -> f32 {
    if st.device.phone {
        return 0.0;
    }
    let chrome = cx.chrome_insets();
    let lights = if cx.titlebar_inset() > 0.0 {
        TITLE_BAND
    } else {
        0.0
    };
    chrome.top.max(chrome.height).max(lights)
}

pub fn view(st: &State, cx: &mut Cx<State>) -> El {
    post_actions::show(st);
    // Text follows the device's text size times the app's own (app.md, Accessibility, Text size).
    let device_scale = cx.system_text_scale();
    text_size::set_plain(st.device.text_size as f32 / 100.0);
    bar::set_solid(cx.system_reduced_transparency());
    let k = text_size::kit(cx.system_dark(), device_scale, st.text_size);
    let [safe_top, right, bottom, left] = cx.safe_area();
    // An image opened at full size covers the window, on Rune's stack, at any width, with the
    // window's controls over it as in an image viewer (D-430-1); its bar keeps clear of them.
    // Every other screen starts below the band that holds them, which drags the window.
    let full = matches!(st.top(), Screen::Image(_));
    let band = controls_band(st, cx);
    let top = if full { safe_top } else { safe_top.max(band) };
    let width = cx.window_size().0 - left - right;
    st.width.set(width);
    let height = cx.window_size().1 - top - bottom.max(cx.keyboard_inset());
    let device = Device {
        pane: [width, height],
        controls: if st.device.phone {
            0.0
        } else {
            cx.titlebar_inset()
        },
        band,
        unsaved: st.unsaved,
        reduced_motion: cx.is_reduced_motion(),
        text_size: st.text_size,
        formatting: st.formatting,
        new_thread: st.new_thread,
        boxed: phone_box::Focus {
            on: st.boxed,
            menu: st.plus,
            tall: cx.window_size().1,
        },
        ..st.device.clone()
    };
    let (inner, to) = match st.screen(*st.nav.root()) {
        Screen::Home(home) if width >= WIDE && !full => wide(st, home, width, &k, &device),
        _ => (
            narrow(st, &k, &device, cx.keyboard_inset() > 0.0),
            narrow_target(st),
        ),
    };
    // On the iPhone the keyboard covers the foot of the window: what is drawn sits above it.
    let body = col()
        .key("screen")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom.max(cx.keyboard_inset()))
        .pl(left)
        .fill(k.c.bg_base)
        // A drop that no box under the pointer takes goes to the box on screen (D-320-1).
        .on_drop_files(move |st: &mut State, paths, tx| attach::dropped(st, to, paths, tx))
        .child(inner);
    let body = match attach::notice_view(st, &k) {
        Some(notice) => body.child(notice),
        None => body,
    };
    let mut layer = Vec::new();
    if !full && band > 0.0 {
        // Nothing is drawn in the band; a press there moves the window, even when the safe
        // area alone already clears the buttons.
        layer.push(
            el().key("window-band")
                .pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(top)
                .window_drag(),
        );
    }
    about_sheet(st, &k, cx.window_size().0, &mut layer);
    search::picker(st, &k, width, &mut layer);
    tickets::picker(st, &k, width, &mut layer);
    phone_box::menu(st, &k, &mut layer);
    mac_box::layer(st, &k, cx, &mut layer);
    pause::layer(st, &k, width, &mut layer);
    hide::layer(st, &k, &mut layer);
    new_thread::layer(st, &k, &mut layer);
    shelf::layer(st, &k, &mut layer);
    post_actions::layer(st, &k, cx, &mut layer);
    cards::layer(st, &k, &mut layer);
    thread::menu::layer(st, &k, cx, &mut layer);
    thread::bar::moving::layer(st, &k, &mut layer);
    setting::layer(st, &k, &mut layer);
    moved::sheet(st, &k, cx.window_size().0, &mut layer);
    signin::sheet(st, &k, cx.window_size().0, &mut layer);
    thread::rail::layer(st, &k, cx, &mut layer);
    enrol::sheet(st, &k, cx.window_size().0, &mut layer);
    rune_kit::root(body, layer)
}

/// The box a drop goes to with one screen drawn: the thread's reply box, else the channel's
/// new-thread box.
fn narrow_target(st: &State) -> Option<attach::Target> {
    match st.top() {
        Screen::Thread(t) => Some(attach::Target::Reply(t.id)),
        Screen::Channel(_) => Some(attach::Target::NewThread),
        _ => None,
    }
}

/// One screen at a time on Rune's stack, which slides and pops by the edge swipe. While the
/// keyboard is up, for any box or field, the bottom bar is hidden.
fn narrow(st: &State, k: &Kit, device: &Device, keyboard: bool) -> El {
    let below = |id: &u64| st.nav.entries().first() != Some(id) && st.nav.entries().contains(id);
    let stack = NavigationStack::new("stack", &st.nav)
        .page(|id| {
            NavigationPage::new(
                format!("s{id}"),
                "",
                draw(st.screen(*id), k, below(id), device),
            )
            .hide_bar(true)
            .background(k.c.bg_base)
            .initial_focus(match st.screen(*id) {
                // Search opens with its field in focus.
                Screen::Search(_) => "search-field",
                _ if st.nav.top() == id => st
                    .opened_focus
                    .filter(|(at, _)| *at == st.nav.focus_generation())
                    .map_or("", |(_, key)| key),
                _ => "",
            })
        })
        .bind(|st: &mut State| &mut st.nav)
        .build(k);
    // The bottom bar is on every screen under 900 points but the address field (Amendment
    // 2026-12-08 (21)); it stays while the screens slide.
    // While iPhone's box is focused, or any field has the keyboard up (app.md, The reply box),
    // the bar is hidden and the stack takes its room; the tree keeps its shape so the box
    // keeps its focus (app.md, The box on iPhone).
    let bar = needs::phone_bar(st, k).or_else(|| bar::view(st, k));
    let hidden = bar.is_some() && (keyboard || phone_box::hides_bar(st));
    match bar {
        // The bar floats: out of flow, pinned to the foot over the stack. The stack keeps the
        // bar's height clear below it, so a thread's reply box and a list's last line are not
        // under the panel.
        Some(bar) => col()
            .w_full()
            .h_full()
            .child(
                col()
                    .key("screen-area")
                    .w_full()
                    .h_full()
                    .pb(if hidden { 0.0 } else { bar::CLEAR })
                    .child(stack),
            )
            .children((!hidden).then(|| bar.pin(Some(0.0), None, Some(0.0), Some(0.0)))),
        None => stack,
    }
}

/// Home's parts as the left column, the place picked in the main column, and the open thread
/// in the rail; and the box a drop goes to: the rail thread's, else the channel's.
fn wide(
    st: &State,
    home: &home::Home,
    width: f32,
    k: &Kit,
    device: &Device,
) -> (El, Option<attach::Target>) {
    let above: Vec<&Screen> = st.open().skip(1).collect();
    let rail = above.last().copied().filter(|s| self::rail(s));
    // A ticket opened from the Tickets list is a second card beside it, until it is opened as a
    // page; a thread in the rail takes its place.
    let card = above.last().copied().filter(|s| ticket_card(s));
    let at = above
        .iter()
        .rposition(|s| !self::rail(s) && !ticket_card(s));
    let place = at.map(|i| above[i]);
    let side = rail.or(card);
    let left = st.widths.left();
    split::set_fits(st.widths.beside(width), solo(st));
    // The side pane is its card and the room right of it (`CARD_GAP`); the widths are the cards'.
    // A ticket's card is always beside its list; a thread's only while the window has room.
    let side_card = side.map_or(0.0, |s| {
        if ticket_card(s) {
            card_width(width - left)
        } else if st.widths.beside(width) && !solo(st) {
            st.widths.thread(width)
        } else {
            0.0
        }
    });
    // What a pane is drawn in: its card's width.
    let drawn_width = if side_card > 0.0 {
        width - left - side_card - 2.0 * CARD_GAP
    } else {
        width - left - CARD_GAP
    };
    let side_inner = side_card;
    // Each pane draws its own header and the line under it from its card (`card`).
    let main_device = Device {
        card: Some(st.cards[0].clone()),
        ..device.clone()
    };
    let side_device = Device {
        card: Some(st.cards[1].clone()),
        ..device.clone()
    };
    // A place opened over another, as Your picture over Settings, goes back to it.
    let main = match (place, at) {
        (Some(s @ Screen::Tickets(_)), Some(i)) => {
            // The list folds by the card it is drawn in, not the window.
            let own = Device {
                pane: [drawn_width, device.pane[1]],
                ..main_device
            };
            draw(s, k, i > 0, &own)
        }
        (Some(s), Some(i)) => draw(s, k, i > 0, &main_device),
        _ => needs::view_home(home, k, &main_device),
    };
    // System, and Settings with the screens it opens, fill the main column; an open thread is
    // kept but not drawn while they show (console-api.md, System and Moving about).
    let system = matches!(place, Some(Screen::System(_)))
        || above.iter().any(|s| matches!(s, Screen::Settings(_)));
    let to = match (rail, place) {
        (Some(Screen::Thread(t)), _) if !system => Some(attach::Target::Reply(t.id)),
        (_, Some(Screen::Channel(_))) => Some(attach::Target::NewThread),
        _ => None,
    };
    // Each pane is the row's height and may shrink to it, so side by side they share the
    // window's top and foot (t-735); a pane scrolls inside, never grows the row.
    let mut middle = el()
        .key("main")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .child(framed(
            k,
            "main-card",
            main,
            // Only the channel's post rows fill over the card's sides (t-1050).
            if matches!(place, Some(Screen::Channel(_))) {
                CARD_BORDER
            } else {
                0.0
            },
        ));
    let mut out = row()
        .w_full()
        .h_full()
        .child(home::column(home, k, &st.device).w(left).min_h(0.0));
    let mut beside = None;
    if let (Some(t), false) = (side, system) {
        let is_card = ticket_card(t);
        let inner = if is_card {
            let own = Device {
                pane: [side_inner, device.pane[1]],
                ..side_device
            };
            draw(t, k, false, &own)
        } else {
            // A report's chart fits its labels to the width it gets, not the window's: the
            // rail's, or the main column's when it covers it. A thread reads the window's pane.
            if matches!(t, Screen::Report(_)) {
                let own = Device {
                    pane: [
                        if side_card > 0.0 {
                            side_inner
                        } else {
                            drawn_width
                        },
                        device.pane[1],
                    ],
                    ..side_device
                };
                draw(t, k, true, &own)
            } else {
                draw(t, k, true, &side_device)
            }
        };
        let drawn = el()
            .key(if is_card { "card" } else { "rail" })
            .h_full()
            .min_h(0.0)
            .fill(k.c.bg_base)
            .child(framed(k, "side-card", inner, 0.0));
        if side_card > 0.0 {
            let w = side_card + CARD_GAP;
            beside = Some((drawn.w(w), width - w - CARD_GAP / 2.0));
        } else {
            middle = middle.child(drawn.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0)));
        }
    }
    out = out.child(middle);
    // Both panes are built: a scrolling area one did not draw no longer holds its line.
    st.cards[0].settle();
    st.cards[1].settle();
    let mut handles = vec![split::left_handle(k, &st.widths, width, left)];
    if let Some((drawn, x)) = beside {
        out = out.child(drawn);
        if rail.is_some() {
            handles.push(split::thread_handle(k, &st.widths, width, x));
        }
    }
    // The handles come last, so they lie over the panes they divide.
    (out.children(handles), to)
}

/// The room between a card and the window's edge, and between two cards; the left column
/// meets the first card with none, as it sits flat on the base.
const CARD_GAP: f32 = 8.0;
/// A card's corners (console-api.md, "A card").
const CARD_RADIUS: f32 = 14.0;

/// A content pane from 900 points, as a card on the window's base (console-api.md, The Mac's
/// shell, "A card"): a hairline border and corners of 14, the pane clipped to them. The holder
/// keeps the pane's own rect, so the widths that drag are the pane's, gap included.
fn framed(k: &Kit, key: &str, pane: El, inset: f32) -> El {
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .min_w(0.0)
        .pt(CARD_GAP)
        .pr(CARD_GAP)
        .pb(CARD_GAP)
        .child(
            col()
                .key(key)
                .w_full()
                .h_full()
                .min_h(0.0)
                .min_w(0.0)
                .fill(k.c.bg_base)
                .radius(CARD_RADIUS)
                .border(CARD_BORDER, k.c.border_muted)
                .clip_rounded(CARD_RADIUS)
                // The border takes no layout room, and a channel's post rows fill their own
                // surface (a swipe row does), so that pane sits inside its sides rather than over
                // them (t-1050). The header and composer leave the top and foot clear.
                .px(inset)
                .child(pane),
        )
}

/// A card's hairline, which its pane sits inside.
const CARD_BORDER: f32 = 1.0;

fn launch() -> State {
    State::new(
        Arc::new(Http::new()),
        Prefs::open(APP_ID),
        Device::this(),
        None,
    )
}

/// How often the app draws again with no one touching it, so that Home's profile line follows
/// the clock: the day changing, the end passing.
const CLOCK_TICK: std::time::Duration = std::time::Duration::from_secs(60);

fn keep_clock_fresh(handle: AppHandle<State>) {
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(CLOCK_TICK);
            handle.update(|_, _| {});
        }
    });
}

/// Keys the whole window answers: Command-K opens search, Escape closes it, and Up, Down and
/// Return go through its rows (Amendment 2026-12-06 (11)).
fn keys(st: &mut State, ev: &KeyEvent, tx: &mut Tx) -> bool {
    match &ev.key {
        Key::Text(t) if ev.mods.cmd && t.eq_ignore_ascii_case("k") => {
            search::open(st);
            true
        }
        Key::Escape => thread::rail::escape(st) || search::escape(st),
        Key::Up | Key::Down | Key::Enter if !ev.mods.cmd && !ev.mods.alt && !ev.mods.shift => {
            search::key(st, &ev.key, tx)
        }
        _ => false,
    }
}

/// The app on `device`, reading through `fetch` and keeping its origin in `prefs`.
pub fn app(fetch: Arc<dyn Fetch>, prefs: Prefs, device: Device) -> App<State> {
    app_with(fetch, prefs, device, Flags::default())
}

/// The app as `main` starts it: the prefs are the ones `flags` names (`--data-dir`, else the
/// default), and the flags reach the state.
pub fn start(fetch: Arc<dyn Fetch>, device: Device, flags: Flags) -> App<State> {
    let prefs = flags.prefs(APP_ID);
    app_with(fetch, prefs, device, flags)
}

/// The app with its own flags and the `prefs` given: a `--data-dir` copy writes no credential.
pub fn app_with(fetch: Arc<dyn Fetch>, prefs: Prefs, device: Device, flags: Flags) -> App<State> {
    let spec = AppSpec::<State> {
        min_size: Some((320.0, 480.0)),
        poll: Some(poll),
        ..AppSpec::new("Yard", (1100.0, 720.0), launch, view)
    };
    // Whether the owner can see the window decides whether a post drawn is seen (app.md, Direct).
    let mut app = App::new(spec)
        .on_key_capture(keys)
        .on_visibility(shown)
        .on_focus(front)
        // The iPhone's push address (app.md, Notifications); Rune's hook does nothing on the Mac yet.
        .on_remote_notification_token(|st, got, _| notify::token(st, got));
    if cfg!(target_os = "macos") {
        for item in mac::items(mac::Enabled::default()) {
            app = app.menu_item(item);
        }
        // Closed, the window hides and the app runs on, its count on the Dock icon.
        app = app
            .keep_running()
            .on_close(mac::closed)
            .on_quit(mac::quit)
            .on_reopen(mac::reopened)
            .on_placement(mac::placed);
        if let Some(placed) = mac::kept_place(&prefs) {
            app = app.window_placement(placed);
        }
    }
    let handle = app.handle();
    let ready = handle.clone();
    let clock = handle.clone();
    let count = handle.clone();
    // A press on a notification, set before the app runs so the one that launched it comes too.
    let pressed = handle.clone();
    crate::platform::notify::on_press(move |thread| {
        pressed.update(move |st, _| notify::pressed(st, thread));
    });
    app.init(move || {
        let mut st = State::new(fetch, prefs, device, Some(handle.clone()));
        st.keep_session = flags.data_dir.is_none();
        st.measure = flags.measure.map(|m| measure::Run::new(m, Some(handle)));
        st
    })
    // A kept origin goes straight to Home, which reads once the first frame is up.
    .on_ready(move |_| {
        ready.update(|st, _| {
            signin::restore(st);
        });
        keep_clock_fresh(clock.clone());
        if cfg!(target_os = "macos") {
            mac::keep_count_fresh(count.clone());
        }
    })
}

/// Test only: counts the answers a read has posted to the UI thread, so a test waits for the
/// next one on a condition instead of sleeping.
#[cfg(test)]
mod band_tests;

#[cfg(test)]
pub(crate) mod posted {
    use std::sync::{Condvar, Mutex};

    static COUNT: Mutex<u64> = Mutex::new(0);
    static BUMPED: Condvar = Condvar::new();

    pub(crate) fn count() -> u64 {
        *COUNT.lock().unwrap()
    }

    /// Called after an answer is queued for the UI thread.
    pub(crate) fn bump() {
        *COUNT.lock().unwrap() += 1;
        BUMPED.notify_all();
    }

    /// Blocks until the count is not `seen`, or for `timeout` at most. True when it moved.
    pub(crate) fn wait_past(seen: u64, timeout: std::time::Duration) -> bool {
        let (count, _) = BUMPED
            .wait_timeout_while(COUNT.lock().unwrap(), timeout, |n| *n == seen)
            .unwrap();
        *count != seen
    }
}
