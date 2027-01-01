//! Shared UI state implementation.

use super::*;

pub struct State {
    pub(super) fetch: Arc<dyn Fetch>,
    /// Refused writes keep running off the UI thread while this app lives.
    pub(super) write_life: Arc<()>,
    pub(super) updating: usize,
    pub(super) prefs: Prefs,
    /// Lands the answer of a read made off the UI thread. `None` only in a `--snap` run.
    pub(super) handle: Option<AppHandle<State>>,
    pub(crate) device: Device,
    /// The About sheet is open.
    pub(crate) about: bool,
    /// The machines a role can run on, and the dialog that chooses one (`placement.rs`).
    pub(super) placement: placement::Placement,
    /// A channel's More menu is open (`hide.rs`).
    pub(super) channel_more: bool,
    /// Home's New thread menu of places is open (`new_thread.rs`).
    pub(super) new_thread: bool,
    /// A shelf item's ⋯ menu and the "Put on shelf" picker (`shelf.rs`).
    pub(super) shelf: shelf::Open,
    /// What is typed in the open destination picker.
    pub(super) destination: destination_picker::Typed,
    /// The thread whose Move menu is open (`thread/bar/moving.rs`).
    pub(super) thread_move: Option<u64>,
    /// A thread's rail, open as a panel or in its ⋯ sheet (`thread/rail.rs`).
    pub(super) rail: thread::rail::Open,
    /// The System panel and its read (`system_panel.rs`).
    pub(super) system_panel: system_panel::Open,
    /// The thread, by its screen's id on the stack, that Expand draws over its channel.
    pub(super) solo: Option<u64>,
    /// The works whose Hide or Show is out or being checked: one write at a time for each, so a
    /// late answer can not undo the owner's last press (`hide.rs`).
    pub(super) hiding: Vec<String>,
    /// Bumped by every read; an answer to an older one changes nothing.
    pub(super) attempt: u64,
    /// Bumped by every read of Settings; only the newest lands.
    pub(super) settings_read: u64,
    /// The newest read of the skills; an older one that lands later changes nothing.
    pub(super) skills_read: u64,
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
    pub(super) nav: NavigationStackState<u64>,
    pub(super) screens: Vec<(u64, Screen)>,
    /// Conversation state mounted by another screen, keyed by that host's navigation id.
    pub(super) hosted_conversations: Vec<(u64, Screen)>,
    pub(super) next: u64,
    /// The frame clock, in seconds, at the last frame.
    pub(super) clock: f64,
    /// When Home reads again by itself.
    pub(super) due: Option<f64>,
    /// Where pictures are kept between launches, by their hash.
    pub(super) pictures: Option<PathBuf>,
    /// Where how the last launch ended is kept, to send once the session is back (`ended`).
    pub(super) ended: Option<PathBuf>,
    /// The hashes of the pictures asked for and not failed: each is asked for once.
    pub(super) asked: HashSet<String>,
    /// Pictures whose load has ended, drawn or not; lets a test wait for one.
    #[cfg(test)]
    pub(crate) tried: u32,
    /// Bumped by each thread opened: tells one screen of a thread from the next of the same one.
    pub(super) opened: u64,
    /// When the thread on top reads again by itself: every [`thread::EVERY`] seconds.
    pub(super) thread_due: Option<f64>,
    /// What an edit lands in when its thread has closed under it.
    pub(super) spare: TextEdit,
    /// What a date picker's edit lands in when its thread has closed under it.
    pub(super) spare_date: rune_kit::DateFieldState,
    /// The same for a date-and-time picker's edit.
    pub(super) spare_moment: rune_kit::DateTimeFieldState,
    /// Replies on their way, by the origin and thread they go to: the number of the send, so a
    /// screen of that thread opened before its answer holds Send (`thread::send`).
    pub(super) going: HashMap<(String, u64), u64>,
    /// New posts on their way, so reopening their channel cannot send a waiting draft twice.
    pub(super) posting: HashSet<(String, String)>,
    /// Card notes on their way, kept across leaving and reopening a thread.
    pub(super) card_writes: HashMap<(String, u64, u64), String>,
    /// The tab open on each ticket's page, by the ticket's id (`ticket/tabs.rs`).
    pub(super) ticket_tabs: HashMap<String, ticket::Tab>,
    /// Ticket comments on their way, also before their thread exists.
    /// System's open tab and fold.
    pub(super) system_kept: system_tabs::Kept,
    /// Bumped by each reply sent.
    pub(super) sends: u64,
    /// The threads, by origin and id, whose edit has a Save out (`thread::edit`).
    pub(super) saving: HashSet<(String, u64)>,
    /// The history of an edited post, while its dialog is open.
    pub(super) history: Option<thread::history::History>,
    /// Signs in: the device's passkey, or a fake under test.
    pub(crate) passkey: Arc<dyn Passkey>,
    /// Where the session's token is kept: the Keychain, or memory under test.
    pub(crate) keychain: Credentials,
    /// The sign-in sheet.
    pub(crate) signin: signin::SignIn,
    /// The channel and Direct pages left, for the session.
    pub(super) pages: page_cache::Cache,
    /// The live pages of Pages; `pages` above is the threads' posts.
    pub(super) live_pages: pages::Kept,
    pub(crate) enrol: enrol::Enrol,
    /// What a gesture lands in when its image has closed under it.
    pub(super) spare_zoom: StageZoom,
    /// The swipe Needs you's rows bind to while no Needs you is drawn.
    pub(super) spare_swipe: rune_kit::SwipeState<u64>,
    /// Needs you's Dismiss writes: kept here so a write outlives the screen that sent it.
    pub(super) dismissals: needs::Writes,
    /// What the owner is doing with Needs you's confirm cards, kept here so a write out outlives
    /// the screen that sent it.
    pub(super) confirms: answers::Cards,
    /// The skills pack as last read, which a `/` in a message box lists.
    pub(super) skills: super::skills::Kept,
    /// Where files attached to drafts are copied between launches.
    pub(super) attached: Option<PathBuf>,
    /// A line over the window, and the clock when it goes.
    pub(super) notice: Option<(String, f64)>,
    /// The code blocks that show their check (`code`).
    pub(super) code_copied: Vec<code::Copied>,
    /// The built-in console host, while the moved-console notice offers it (`moved`).
    pub(crate) moved: Option<String>,
    /// This device's notifications: the permission and the address sent.
    pub(super) notify: notify::Status,
    /// iPhone's box that is focused, drawn as a card with the tab bar hidden (`phone_box`).
    pub(super) boxed: Option<attach::Target>,
    /// The element the screen just opened focuses, with the stack's focus generation it opened
    /// at (see [`focus_opened`]).
    pub(super) opened_focus: Option<(u64, &'static str)>,
    /// iPhone's box whose + menu is open.
    pub(super) plus: Option<attach::Target>,
    /// The open model menu of a message box.
    pub(super) picking: Option<model_pick::Open>,
    /// Picks being written, by thread and group: the newest one chosen.
    pub(super) picks_out: std::collections::HashMap<(u64, model_pick::Group), String>,
    /// The Mac box's formatting row is shown, kept on the device (`mac_box`).
    pub(super) formatting: bool,
    /// The Mac box's link popover, while open: the box it edits and its fields.
    pub(super) link: Option<(attach::Target, rich::LinkForm)>,
    /// Where the Mac box's caret was last drawn, in window points: the link popover opens there.
    pub(super) link_at: Cell<Option<[f32; 4]>>,
    /// The width the screens were last drawn in, inside the safe area: whether a thread in the
    /// rail covers the main column ([`split::Widths::beside`]) is a question of it.
    pub(super) width: Cell<f32>,
    /// The left column's and the thread's widths kept on the device (`split`).
    pub(super) widths: split::Widths,
    /// The line under the header of the main card and of the side card, kept here so each holds
    /// across the views drawn between two frames (`card`).
    pub(super) cards: [card::Card; 2],
    /// The place in the main column and the thread each place keeps (`places`).
    pub(super) places: places::Places,
    /// What the menu's commands could run on when it was last set (`mac::sync`).
    pub(super) menu: Option<mac::Enabled>,
    /// The window is closed and the app runs on: Home reads all the same, for the Dock count.
    pub(super) closed: bool,
    /// The window is off screen: minimised or hidden on the Mac, the app in the background on
    /// iPhone. A post drawn meanwhile is not seen (app.md, Direct).
    pub(crate) hidden: bool,
    /// The app is not in front: another app is active on the Mac, or iPhone's app is inactive.
    pub(crate) behind: bool,
    /// The count on the Dock icon.
    pub(super) badge: Option<u32>,
    /// The window's place, kept when it closes.
    pub(super) placed: Option<WindowPlacement>,
    /// The last write to the app's settings failed; the value stays in memory for this run.
    pub(super) unsaved: bool,
    /// A post's actions and a thread's ⋯ (`post_actions.rs`, `thread/menu.rs`).
    pub(super) acts: post_actions::Acts,
    /// The posted pages read, and what the owner has done to them.
    pub(super) posted: thread::pages::Pages,
    /// The app's own text size, in percent of the device's, kept on the device (`text_size`).
    pub(crate) text_size: u32,
    /// Light or dark as chosen in Settings, kept on the device (`theme`).
    pub(crate) theme: ColorScheme,
    /// A sign-in keeps its token in the Keychain; not in a `--data-dir` copy, which writes no
    /// credential.
    pub(crate) keep_session: bool,
    /// The state `--measure-state` puts the window in (`measure.rs`).
    pub(super) measure: Option<measure::Run>,
    /// Shared with the submission callback only during an opt-in measurement.
    #[cfg(target_os = "macos")]
    pub(super) app_measure: Option<std::rc::Rc<std::cell::RefCell<app_measure::Timing>>>,
    /// The figures of ordinary use, off in a measuring run and a `--data-dir` copy.
    pub(super) speed: Option<std::cell::RefCell<daily_speed::Tracker>>,
    /// iOS observes confirmed frames without waking the app to access its state.
    #[cfg(any(target_os = "ios", test))]
    pub(super) speed_frames: Option<std::rc::Rc<std::cell::RefCell<daily_speed::Frames>>>,
    /// The last System and Tickets reads that landed, drawn when either opens again (`last`).
    pub(super) last: last::Last,
}

/// A stack holding `root` alone. Under test a push and a pop finish at once, so a test sees
/// one screen; in the app they slide.
pub(super) fn stack(root: u64) -> NavigationStackState<u64> {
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
        let keychain = if cfg!(test) {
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
            live_pages: pages::Kept::default(),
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
            speed: None,
            #[cfg(any(target_os = "ios", test))]
            speed_frames: None,
            last: last::Last::default(),
            spare_zoom: StageZoom::default(),
            spare_swipe: Default::default(),
            dismissals: Default::default(),
            confirms: Default::default(),
            skills: Default::default(),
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
            placement: Default::default(),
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
            skills_read: 0,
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
            posted: thread::pages::Pages::default(),
        }
    }

    /// When Home reads again by itself.
    #[cfg(test)]
    pub(crate) fn due(&self) -> Option<f64> {
        self.due
    }

    /// The origin kept from the last address that passed.
    pub(crate) fn kept(&self) -> Option<String> {
        crate::prefs::get(&self.prefs, ORIGIN)
    }

    pub(super) fn screen(&self, id: u64) -> &Screen {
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
    pub(super) fn open(&self) -> impl Iterator<Item = &Screen> {
        self.nav.entries().iter().map(|id| self.screen(*id))
    }

    /// Drops the screens Rune's stack no longer holds or draws.
    pub(super) fn prune(&mut self) {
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
