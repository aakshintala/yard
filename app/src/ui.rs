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
/// `Variant: module` here. After the `;` are the screens whose content `State` holds, drawn by
/// `view(&State, &Kit, back, &Device)`.
macro_rules! screens {
    ($($variant:ident: $module:ident),* ; $($held:ident: $from:ident),* $(,)?) => {
        // The stack holds few screens; their size does not matter.
        #[allow(clippy::large_enum_variant)]
        pub(crate) enum Screen {
            $($variant($module::$variant),)*
            $($held($from::$held),)*
        }

        fn draw(st: &State, screen: &Screen, k: &Kit, back: bool, device: &Device) -> El {
            match screen {
                $(Screen::$variant(s) => $module::view(s, k, back, device),)*
                $(Screen::$held(_) => $from::view(st, k, back, device),)*
            }
        }

        /// The screen's name, as the report on how the app last ended names the one in front.
        fn name(screen: &Screen) -> &'static str {
            match screen {
                $(Screen::$variant(_) => stringify!($variant),)*
                $(Screen::$held(_) => stringify!($held),)*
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
    SkillSelections: skill_selections,
    SkillText: skill_text,
    SkillsSettings: skills_settings,
    Sheet: sheet,
    Shelf: shelf,
    Stub: stub,
    System: system,
    Thread: thread,
    Ticket: ticket,
    TextFile: text_file,
    Recent: recent,
    TicketSheet: ticket_sheet,
    Tickets: tickets;
    Pages: pages,
}

mod about;
#[cfg(test)]
mod about_tests;
pub(crate) mod answers;
#[cfg(target_os = "macos")]
mod app_measure;
#[cfg(any(target_os = "macos", test))]
mod app_scroll_measure;
pub(crate) mod attach;
pub(crate) mod bar;
pub(crate) mod card;
pub(crate) mod cards;
mod code;
pub(crate) mod compose;
mod conversation;
mod daily_speed;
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
mod page;
mod page_cache;
mod page_frame;
#[cfg(feature = "page-viewer")]
pub mod page_viewer;
mod pages;
mod pause;
mod phone_box;
mod placement;
mod places;
mod post_actions;
mod pull;
mod reports;
pub(crate) mod rich;
mod rounds;
mod row_text;
pub(crate) mod signin;
mod skill_selections;
mod skill_text;
mod skills;
mod skills_settings;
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
mod skills_tests;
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

/// From this width the window is the left column, the main column and the rail (Amendment
/// 2026-12-06 (10)); under it, one screen at a time with the bottom bar.
pub(crate) const WIDE: f32 = 900.0;

mod controls;
mod device;
mod poll;
mod reading;
mod state;

pub(crate) use controls::{Fit, check, local, when, wrapping};
pub use device::Device;
pub(crate) use poll::shown;
use poll::{expand, front, poll};
use reading::{part, read, run};
pub use state::State;
use state::stack;

/// The state `AppSpec` names; `app_with`'s `init` takes its place.
fn launch() -> State {
    let (fetch, prefs) = (Arc::new(Http::new()), Prefs::open(APP_ID));
    State::new(fetch, prefs, Device::this(), None)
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
            placement::escape(st)
                || system_panel::escape(st)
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
#[cfg(test)]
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
        .release_surface_when_hidden(std::time::Duration::from_secs(5))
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
    // Rune holds one such callback, so ordinary use is not timed in a measuring run.
    #[cfg(target_os = "macos")]
    if let Some(timing) = timing.clone() {
        app = app.on_frame_drawn(move |_| timing.borrow_mut().drawn());
    }
    let ordinary = daily_speed::wanted(&flags);
    #[cfg(target_os = "ios")]
    let speed_frames = std::rc::Rc::new(std::cell::RefCell::new(daily_speed::Frames::default()));
    #[cfg(target_os = "ios")]
    if ordinary {
        let frames = speed_frames.clone();
        app = app.on_frame_observation_when(rune::FrameGate::new(true), move |event| {
            frames.borrow_mut().observe(event);
        });
    }
    if ordinary && !cfg!(target_os = "ios") {
        app = app.on_frame_drawn(|rt| daily_speed::drawn(&rt.state));
    }
    let handle = app.handle();
    let reports = handle.clone();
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
        if ordinary {
            st.speed = Some(daily_speed::Tracker::new(&st).into());
            #[cfg(target_os = "ios")]
            {
                st.speed_frames = Some(speed_frames);
            }
            crate::platform::on_reports(move |found| {
                reports.update(move |st, _| daily_speed::reported(st, &found));
            });
        }
        st
    })
    // A kept origin goes straight to Home, which reads once the first frame is up.
    .on_ready(move |_| {
        #[cfg(target_os = "ios")]
        let (wall, frame_clock) = (std::time::SystemTime::now(), std::time::Instant::now());
        ready.update(move |st, _| {
            #[cfg(target_os = "ios")]
            daily_speed::ios_ready(st, wall, frame_clock);
            signin::restore(st);
        });
        keep_clock_fresh(clock.clone());
        if cfg!(target_os = "macos") {
            count.set_color_scheme(chosen);
            mac::keep_count_fresh(count.clone());
        }
    })
}

#[cfg(test)]
mod surface_tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn app_requests_surface_release_after_five_seconds() {
        let app = app(Arc::new(Fake::console()), Prefs::memory(), Device::this());
        assert_eq!(
            app.release_surface_hidden,
            Some(std::time::Duration::from_secs(5))
        );
    }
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
