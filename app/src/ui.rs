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
    App, AppHandle, AppSpec, ColorScheme, Cx, El, Key, KeyEvent, LocalTime, TextEdit, Tx,
    WindowPlacement, col, el, row, text,
};
use rune_kit::shell::{DEFAULT_TRANSITION_SECS, NavigationPage};
use rune_kit::{Button, Checkbox, Dialog, Kit, NavigationStack, NavigationStackState, StageZoom};

use crate::bundle::{self, Info};
#[cfg(not(target_arch = "wasm32"))]
use crate::client::Http;
use crate::client::{Fetch, ReadError};
use crate::flags::Flags;
use crate::platform::{self, Passkey};
use crate::profile::{self, Profile};

// Each screen's module is declared here as a plain item, not by the macro below: `cargo fmt`
// does not follow a module that a macro declares, so its file would escape the format check.
pub mod act;
pub mod channel;
pub mod field;
pub mod hidden;
pub mod home;
pub mod image;
pub mod new_channel;
pub mod no_post;
pub mod notifications;
pub mod passkey;
pub mod picture;
pub mod recent;
pub mod report;
pub mod search;
pub mod section;
pub mod session;
pub mod setting;
pub mod settings;
pub mod sheet;
pub mod shelf;
pub mod stub;
pub mod system;
pub mod text_file;
pub mod thread;
pub mod ticket;
pub mod ticket_sheet;
pub mod tickets;

/// The list of screens. Each line is `Variant: module`, where `src/ui/<module>.rs` holds
/// `pub struct Variant` and `pub fn view(&Variant, &Kit, back: bool, &Device) -> El`; `back` is true when a
/// screen is under it on the stack. A new screen adds two lines: `pub mod <module>;` above, and
/// `Variant: module` here.
macro_rules! screens {
    ($($variant:ident: $module:ident),* $(,)?) => {
        // The stack holds few screens; their size does not matter.
        #[allow(clippy::large_enum_variant)]
        pub(crate) enum Screen {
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
    NewChannel: new_channel,
    NoPost: no_post,
    Notifications: notifications,
    Passkey: passkey,
    Picture: picture,
    Report: report,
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
    TextFile: text_file,
    Recent: recent,
    TicketSheet: ticket_sheet,
    Tickets: tickets,
}

mod about;
#[cfg(test)]
mod about_tests;
pub(crate) mod answers;
#[cfg(target_os = "macos")]
mod app_measure;
#[cfg(target_os = "macos")]
mod app_scroll_measure;
pub(crate) mod attach;
pub(crate) mod bar;
pub(crate) mod card;
pub(crate) mod cards;
mod code;
pub(crate) mod compose;
mod conversation;
mod destination_picker;
mod dialog_surface;
mod display_names;
mod emoji;
pub(crate) mod enrol;
mod hide;
pub(crate) mod icons;
mod last;
mod layout;
mod lines;
mod link_cut;
pub(crate) mod links;
pub(crate) mod mac;
mod mac_box;
pub(crate) mod mark;
mod measure;
mod model_pick;
mod moved;
mod nav;
mod needs;
mod new_thread;
mod notify;
mod owner_cards;
// Only the feature-gated inspection window draws a page today.
#[cfg_attr(not(test), allow(dead_code))]
mod page;
mod page_cache;
#[cfg(all(feature = "page-viewer", not(target_arch = "wasm32")))]
pub mod page_viewer;
mod pause;
mod phone_box;
mod places;
mod post_actions;
mod pull;
mod reports;
pub(crate) mod rich;
mod rounds;
mod row_text;
pub(crate) mod signin;
pub(crate) mod split;
mod system_fuel;
mod system_glance;
mod system_machines;
mod system_page;
mod system_panel;
#[cfg(test)]
mod system_panel_tests;
mod system_tabs;
mod system_work;
mod tabbed;
mod tables;
pub(crate) mod text_size;
pub(crate) mod theme;

use layout::{CARD_GAP, narrow_target};
pub(crate) use layout::{open_about, view};
pub(crate) use nav::{back, focus_opened, open_place, open_thread, push, reset};
use nav::{rail, rail_covers, sheet_over_thread, solo, thread, ticket_card, uncover_main};

#[cfg(test)]
mod display_names_tests;
#[cfg(test)]
mod every_role_tests;
#[cfg(test)]
mod find_lint_tests;
#[cfg(test)]
mod foot_tests;
#[cfg(test)]
mod places_tests;
#[cfg(test)]
mod sample_tests;
#[cfg(test)]
mod system_layout_tests;
#[cfg(test)]
mod system_tabs_tests;
#[cfg(test)]
pub(crate) mod system_tests;

/// The app's identifier: where its settings are kept.
pub const APP_ID: &str = "dev.yard.app";
/// The settings key of the kept origin.
const ORIGIN: &str = "origin";

/// Keeps `origin` in `prefs`, as an address that passed is kept: the next State opens on Home.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn keep_origin(prefs: &mut Prefs, origin: &str) {
    // Prefs held in memory, where a set cannot fail.
    let _ = crate::prefs::set(prefs, ORIGIN, &origin.to_owned());
}

/// From this width the window is the left column, the main column and the rail (Amendment
/// 2026-12-06 (10)); under it, one screen at a time with the bottom bar.
pub(crate) const WIDE: f32 = 900.0;

/// What the app knows of the device it runs on.
#[derive(Clone)]
pub struct Device {
    /// The iPhone, where the number keyboard is used; About opens from the version at the foot
    /// of Settings on both, and on the Mac from the app's menu too.
    pub(crate) phone: bool,
    /// The profile the app was installed with.
    pub(crate) profile: Profile,
    /// The version and commit the app's bundle records.
    pub info: Info,
    /// The clock, in milliseconds since 1970 UTC.
    pub(crate) now: fn() -> i64,
    /// The time zone its days are read in.
    pub(crate) zone: profile::Zone,
    /// The size of the window inside its safe area, in points, as it was last drawn.
    pub(crate) pane: [f32; 2],
    /// Points the window's own controls take at the leading edge of its top, as last drawn: the
    /// Mac's close, minimise and zoom buttons. 0 on the iPhone.
    pub(crate) controls: f32,
    /// Points at the top of the window that its controls take, as last drawn: the band the
    /// full-size image keeps its own controls below. 0 on the iPhone.
    pub(crate) band: f32,
    /// The last write to the app's settings failed: what they keep lasts only until the app
    /// quits (D-605-1). Set from the state when drawn.
    pub(crate) unsaved: bool,
    /// iPhone's box: which is focused and whose + menu is open (`phone_box`). Set when drawn.
    pub(crate) boxed: phone_box::Focus,
    /// The box whose model menu is open.
    pub(crate) picking: Option<attach::Target>,
    /// The app's own text size, in percent of the device's (`text_size`): the device's first step
    /// in `State::device`, which Actual size goes back to, and the step drawn once drawn.
    pub(crate) text_size: u32,
    /// The kept theme, "System", "Light" or "Dark" (`theme`), for Settings' row. Set from the
    /// state when drawn.
    pub(crate) theme: ColorScheme,
    /// The Mac box's formatting row is shown (`mac_box`). Set from the state when drawn.
    pub(crate) formatting: bool,
    /// Home's New thread menu is open (`new_thread`). Set from the state when drawn.
    pub(crate) new_thread: bool,
    /// The System panel is open (`system_panel`). Set from the state when drawn.
    pub(crate) system_panel: bool,
    /// The pane is drawn as a card, with the line under its header (`card`). `None` under 900
    /// points and on the iPhone, and on a screen drawn outside the Mac's shell. Set by `wide`.
    pub(crate) card: Option<card::Card>,
    /// The system asks for reduced motion: the full-size image fades as a drag closes it rather
    /// than following the finger (t-1168). Set when drawn.
    pub(crate) reduced_motion: bool,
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
            picking: None,
            text_size: text_size::first(cfg!(target_os = "ios")),
            theme: ColorScheme::System,
            formatting: true,
            new_thread: false,
            system_panel: false,
            card: None,
            reduced_motion: false,
        }
    }
}

pub struct State {
    fetch: Arc<dyn Fetch>,
    /// Refused writes keep running off the UI thread while this app lives.
    write_life: Arc<()>,
    updating: usize,
    prefs: Prefs,
    /// Lands the answer of a read made off the UI thread. `None` only in a `--snap` run.
    handle: Option<AppHandle<State>>,
    pub(crate) device: Device,
    /// The About sheet is open.
    pub(crate) about: bool,
    /// A channel's More menu is open (`hide.rs`).
    channel_more: bool,
    /// Home's New thread menu of places is open (`new_thread.rs`).
    new_thread: bool,
    /// A shelf item's ⋯ menu and the "Put on shelf" picker (`shelf.rs`).
    shelf: shelf::Open,
    /// What is typed in the open destination picker.
    destination: destination_picker::Typed,
    /// The thread whose Move menu is open (`thread/bar/moving.rs`).
    thread_move: Option<u64>,
    /// A thread's rail, open as a panel or in its ⋯ sheet (`thread/rail.rs`).
    rail: thread::rail::Open,
    /// The System panel and its read (`system_panel.rs`).
    system_panel: system_panel::Open,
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
    pub(crate) settings_landed: u64,
    /// Reads whose answer has arrived, stale or not; lets a test wait for one.
    #[cfg(test)]
    pub(crate) landed: u32,
    /// Answers of `run` applied on the UI thread; lets a test wait for the answer it asked for.
    #[cfg(test)]
    pub(crate) ran: u32,
    /// Thread reads answered, the dropped ones included (tests only).
    #[cfg(test)]
    pub(crate) thread_answers: u32,
    /// The pick writes started, which a test reads to see that a second one waits.
    #[cfg(test)]
    pub(crate) pick_writes: u32,
    /// The open screens, by id, the one drawn last on top. Rune's stack holds the ids; a screen
    /// it has popped stays here until its slide out is over.
    nav: NavigationStackState<u64>,
    screens: Vec<(u64, Screen)>,
    /// Conversation state mounted by another screen, keyed by that host's navigation id.
    hosted_conversations: Vec<(u64, Screen)>,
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
    pub(crate) tried: u32,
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
    /// New posts on their way, so reopening their channel cannot send a waiting draft twice.
    posting: HashSet<(String, String)>,
    /// Card notes on their way, kept across leaving and reopening a thread.
    card_writes: HashMap<(String, u64, u64), String>,
    /// The tab open on each ticket's page, by the ticket's id (`ticket/tabs.rs`).
    ticket_tabs: HashMap<String, ticket::Tab>,
    /// Ticket comments on their way, also before their thread exists.
    /// System's open tab and fold.
    system_kept: system_tabs::Kept,
    /// Bumped by each reply sent.
    sends: u64,
    /// The threads, by origin and id, whose edit has a Save out (`thread::edit`).
    saving: HashSet<(String, u64)>,
    /// The history of an edited post, while its dialog is open.
    history: Option<thread::history::History>,
    /// Signs in: the device's passkey, or a fake under test.
    pub(crate) passkey: Arc<dyn Passkey>,
    /// Where the session's token is kept: the Keychain, or memory under test.
    pub(crate) keychain: Credentials,
    /// The sign-in sheet.
    pub(crate) signin: signin::SignIn,
    /// The channel and Direct pages left, for the session.
    pages: page_cache::Cache,
    pub(crate) enrol: enrol::Enrol,
    /// What a gesture lands in when its image has closed under it.
    spare_zoom: StageZoom,
    /// The swipe Needs you's rows bind to while no Needs you is drawn.
    spare_swipe: rune_kit::SwipeState<u64>,
    /// Needs you's Dismiss writes: kept here so a write outlives the screen that sent it.
    dismissals: needs::Writes,
    /// What the owner is doing with Needs you's confirm cards, kept here so a write out outlives
    /// the screen that sent it.
    confirms: answers::Cards,
    /// Where files attached to drafts are copied between launches.
    attached: Option<PathBuf>,
    /// A line over the window, and the clock when it goes.
    notice: Option<(String, f64)>,
    /// The code blocks that show their check (`code`).
    code_copied: Vec<code::Copied>,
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
    /// The open model menu of a message box.
    picking: Option<model_pick::Open>,
    /// Picks being written, by thread and group: the newest one chosen.
    picks_out: std::collections::HashMap<(u64, model_pick::Group), String>,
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
    /// Light or dark as chosen in Settings, kept on the device (`theme`).
    pub(crate) theme: ColorScheme,
    /// A sign-in keeps its token in the Keychain; not in a `--data-dir` copy, which writes no
    /// credential.
    pub(crate) keep_session: bool,
    /// The state `--measure-state` puts the window in (`measure.rs`).
    measure: Option<measure::Run>,
    /// Shared with the submission callback only during an opt-in measurement.
    #[cfg(target_os = "macos")]
    app_measure: Option<std::rc::Rc<std::cell::RefCell<app_measure::Timing>>>,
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
    pub(crate) fn new(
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
        // A browser has no Keychain: the web build keeps a session for the run alone.
        let keychain = if cfg!(any(test, target_arch = "wasm32")) {
            Credentials::memory()
        } else {
            Credentials::system()
        };
        image::forget(handle.as_ref());
        image::share::sweep_at_start();
        attach::thumb::start(attach::dir(prefs.path()));
        State {
            passkey: platform::passkey(handle.as_ref()),
            keychain,
            signin: signin::SignIn::default(),
            pages: page_cache::Cache::default(),
            enrol: enrol::Enrol::default(),
            pictures: crate::pictures::dir(prefs.path()),
            ended: crate::ended::dir(prefs.path()),
            attached: attach::dir(prefs.path()),
            notice: None,
            code_copied: Vec::new(),
            moved,
            notify: notify::Status::default(),
            boxed: None,
            opened_focus: None,
            plus: None,
            picking: None,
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
            #[cfg(target_os = "macos")]
            app_measure: None,
            last: last::Last::default(),
            spare_zoom: StageZoom::default(),
            spare_swipe: Default::default(),
            dismissals: Default::default(),
            confirms: Default::default(),
            asked: HashSet::new(),
            #[cfg(test)]
            tried: 0,
            fetch,
            picks_out: Default::default(),
            write_life: Arc::new(()),
            updating: 0,
            posting: HashSet::new(),
            widths: split::Widths::kept(&prefs),
            cards: [card::Card::new("main-rule"), card::Card::new("side-rule")],
            places: places::Places::default(),
            text_size: text_size::kept(&prefs, device.text_size),
            theme: theme::kept(&prefs),
            prefs,
            handle,
            device,
            about: false,
            channel_more: false,
            new_thread: false,
            shelf: shelf::Open::default(),
            destination: Default::default(),
            thread_move: None,
            rail: thread::rail::Open::default(),
            system_panel: system_panel::Open::default(),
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
            #[cfg(test)]
            thread_answers: 0,
            #[cfg(test)]
            pick_writes: 0,
            nav: stack(0),
            screens: vec![(0, screen)],
            hosted_conversations: Vec::new(),
            next: 1,
            clock: 0.0,
            due: None,
            opened: 0,
            thread_due: None,
            spare: TextEdit::default(),
            spare_date: rune_kit::DateFieldState::empty(),
            spare_moment: rune_kit::DateTimeFieldState::empty(),
            going: HashMap::new(),
            card_writes: HashMap::new(),
            ticket_tabs: HashMap::new(),
            system_kept: system_tabs::Kept::default(),
            sends: 0,
            saving: HashSet::new(),
            history: None,
            acts: post_actions::Acts::new(),
        }
    }

    /// When Home reads again by itself.
    #[cfg(test)]
    pub(crate) fn due(&self) -> Option<f64> {
        self.due
    }

    /// Whether the first screen is Home, not the address field.
    #[cfg(test)]
    pub(crate) fn opens_on_home(&self) -> bool {
        matches!(self.screens.first(), Some((_, Screen::Home(_))))
    }

    /// The origin kept from the last address that passed.
    pub(crate) fn kept(&self) -> Option<String> {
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
    pub(crate) fn top(&self) -> &Screen {
        self.screen(*self.nav.top())
    }

    pub(crate) fn top_mut(&mut self) -> &mut Screen {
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
    pub(crate) fn depth(&self) -> usize {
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
        let session = (!self.signin.ended()).then(|| signin::signed(self));
        for (i, screen) in self
            .hosted_conversations
            .iter_mut()
            .chain(self.screens.iter_mut())
        {
            if let Screen::Channel(c) = screen {
                channel::visit::left(&mut self.pages, c, entries.contains(i), session);
            }
        }
        self.hosted_conversations
            .retain(|(i, _)| entries.contains(i) || leaving == Some(*i));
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

/// Expand and Collapse thread: the top screen, if it is the thread `id`, covers its channel or
/// goes back beside it.
pub(in crate::ui) fn expand(st: &mut State, id: u64, on: bool) {
    if let Screen::Thread(t) = st.top()
        && t.id == id
    {
        st.solo = on.then_some(*st.nav.top());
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
    channel::gate(st);
    channel::direct::check(st);
}

/// The app went behind another, or came to the front. On the iPhone it is also inactive when the
/// app switcher or Control Center is open, which `ended` is told too (t-1704).
fn front(st: &mut State, focused: bool, _: &mut Tx) {
    crate::ended::focus(focused);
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
    changed |= system::retry(st, now, tx);
    changed |= answers::reveal(st, tx);
    changed |= search::tick(st, now, tx);
    channel::gate(st);
    changed |= channel::uncover(st);
    changed |= channel::dwell(st, now, tx);
    changed |= channel::seek(st, tx);
    changed |= needs::tick(st, now, tx);
    changed |= measure::step(st, now, tx);
    #[cfg(target_os = "macos")]
    if home::nav_now(st).is_some()
        && let Some(timing) = &st.app_measure
    {
        timing.borrow_mut().home_ready();
    }
    #[cfg(target_os = "macos")]
    {
        changed |= app_measure::step(st, now, tx);
    }
    crate::ended::tick(name(st.top()));
    mac::sync(st);
    changed |= shelf::sync(st);
    changed |= sheet::sync(st);
    if home::pulled(st) {
        changed |= home::pull_read(st);
    }
    changed |= home::title_moved(st);
    // The browser test waits for this (`web-test.mjs`).
    #[cfg(target_arch = "wasm32")]
    if home::settled(st) {
        crate::web::home_read();
    }
    changed |= channel::pulled(st);
    changed |= thread::pulled(st);
    changed |= recent::pulled(st);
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
            changed |= sheet::tick(st);
            changed |= shelf::tick(st);
            changed |= tickets::tick(st);
            changed |= recent::tick(st);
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
    if thread(st.conversation_top()) || matches!(st.top(), Screen::Ticket(_)) {
        match st.thread_due {
            Some(due) if now >= due => {
                st.thread_due = Some(now + thread::EVERY);
                changed |= thread::tick(st);
                changed |= ticket::comments::tick(st);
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
    let shown = st.code_copied.len();
    st.code_copied.retain(|c| now < c.until);
    changed |= st.code_copied.len() != shown;
    for c in &st.code_copied {
        tx.wake_at(c.until);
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
    let life = Arc::downgrade(&st.write_life);
    let waiting = handle.clone();
    let signed = signin::signed(st);
    rune::task::spawn("read", move || {
        let watch = signin::Watch::new(&*fetch);
        let pause = move |delay| {
            if life.strong_count() == 0 {
                return false;
            }
            #[cfg(not(target_arch = "wasm32"))]
            std::thread::sleep(delay);
            #[cfg(target_arch = "wasm32")]
            let _ = delay;
            life.strong_count() != 0 && !cfg!(target_arch = "wasm32")
        };
        let changed = move |active| {
            waiting.update(move |st, _| {
                if active {
                    st.updating += 1;
                } else {
                    st.updating = st.updating.saturating_sub(1);
                }
            });
        };
        let answer = {
            let updating = crate::client::updating::Waiting::new(&watch, &pause, &changed);
            work(&updating)
        };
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

/// The state `AppSpec` names; `app_with`'s `init` takes its place.
fn launch() -> State {
    #[cfg(not(target_arch = "wasm32"))]
    let (fetch, prefs) = (Arc::new(Http::new()), Prefs::open(APP_ID));
    #[cfg(target_arch = "wasm32")]
    let (fetch, prefs) = (Arc::new(crate::sample::Sample), crate::sample::prefs());
    State::new(fetch, prefs, Device::this(), None)
}

/// How often the app draws again with no one touching it, so that Home's profile line follows
/// the clock: the day changing, the end passing.
const CLOCK_TICK: std::time::Duration = std::time::Duration::from_secs(60);

fn keep_clock_fresh(handle: AppHandle<State>) {
    // A browser has no threads; the web build's times do not refresh by themselves yet.
    if cfg!(target_arch = "wasm32") {
        return;
    }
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
    // An open destination picker is over everything: these keys are its own.
    if destination_picker::is_open(st) && !ev.mods.cmd {
        return destination_picker::key(st, ev, tx);
    }
    match &ev.key {
        Key::Text(t) if ev.mods.cmd && t.eq_ignore_ascii_case("k") => {
            search::open(st);
            true
        }
        Key::Escape => {
            system_panel::escape(st)
                || thread::subscribers::escape(st)
                || thread::rail::escape(st)
                || sheet::escape(st)
                || search::escape(st)
        }
        Key::Up | Key::Down | Key::Enter if !ev.mods.cmd && !ev.mods.alt && !ev.mods.shift => {
            search::key(st, &ev.key, tx)
        }
        _ => false,
    }
}

/// The app on `device`, reading through `fetch` and keeping its origin in `prefs`.
#[cfg(any(test, target_arch = "wasm32"))]
pub(crate) fn app(fetch: Arc<dyn Fetch>, prefs: Prefs, device: Device) -> App<State> {
    app_with(fetch, prefs, device, Flags::default())
}

/// The app as `main` starts it: the prefs are the ones `flags` names (`--data-dir`, else the
/// default), and the flags reach the state.
pub fn start(fetch: Arc<dyn Fetch>, device: Device, flags: Flags) -> App<State> {
    let prefs = flags.prefs(APP_ID);
    app_with(fetch, prefs, device, flags)
}

/// The app with its own flags and the `prefs` given: a `--data-dir` copy writes no credential.
pub(crate) fn app_with(
    fetch: Arc<dyn Fetch>,
    prefs: Prefs,
    device: Device,
    flags: Flags,
) -> App<State> {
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
    // The iPhone's status bar, and the Mac's window, open in the kept theme (app.md, Theme). On
    // iPhone the window is given no scheme: Rune then holds it for the app's whole life, and
    // "System" chosen later would not follow the device.
    let chosen = theme::kept(&prefs);
    app = app.system_chrome(theme::chrome(chosen));
    if cfg!(target_os = "macos") {
        app = app.color_scheme(chosen);
    }
    #[cfg(target_os = "macos")]
    let timing = flags.measure_app.then(|| {
        std::rc::Rc::new(std::cell::RefCell::new(app_measure::Timing::new(
            crate::platform::process_start::process_start(),
            flags.measure.is_none(),
        )))
    });
    #[cfg(target_os = "macos")]
    if let Some(timing) = timing.clone() {
        app = app.on_frame_drawn(move |_| timing.borrow_mut().drawn());
    }
    let handle = app.handle();
    let ready = handle.clone();
    let clock = handle.clone();
    let count = handle.clone();
    // A press on a notification, set before the app runs so the one that launched it comes too.
    let pressed = handle.clone();
    crate::platform::notify::on_press(move |press| {
        pressed.update(move |st, _| notify::pressed(st, press));
    });
    app.init(move || {
        let mut st = State::new(fetch, prefs, device, Some(handle.clone()));
        st.keep_session = flags.data_dir.is_none();
        st.measure = flags.measure.map(|m| measure::Run::new(m, Some(handle)));
        #[cfg(target_os = "macos")]
        {
            st.app_measure = timing;
        }
        st
    })
    // A kept origin goes straight to Home, which reads once the first frame is up.
    .on_ready(move |_| {
        ready.update(|st, _| {
            signin::restore(st);
        });
        keep_clock_fresh(clock.clone());
        if cfg!(target_os = "macos") {
            count.set_color_scheme(chosen);
            mac::keep_count_fresh(count.clone());
        }
    })
}

/// Test only: counts the answers a read has posted to the UI thread, so a test waits for the
/// next one on a condition instead of sleeping.
#[cfg(test)]
mod updating_tests;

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
