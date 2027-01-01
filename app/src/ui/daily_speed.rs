//! Times ordinary use of the app for its daily speed figures (app.md, "Daily speed figures"):
//! the start, each screen's opening and scrolling, noted as frames are drawn, and takes in the
//! system's own reports on the app. `crate::speed`
//! keeps and sums the figures; here they are taken, saved and sent. Nothing here asks for a
//! frame, sets a timer or shows anything.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use super::{Screen, State, channel, home, signin, system, thread};
use crate::speed::{Days, Report, Timing};

#[cfg(any(target_os = "ios", test))]
mod ios;
#[cfg(any(target_os = "ios", test))]
use ios::flush;
#[cfg(any(target_os = "ios", test))]
pub(super) use ios::{Frames, capture};

/// Longer than this is a machine that slept or a read that waited for a connection.
const LONGEST: Duration = Duration::from_secs(60);
/// A longer gap between two scrolling frames is a finger held still, not a slow frame.
const PAUSE: Duration = Duration::from_millis(250);
/// Milliseconds before a day that was not taken is sent again in the same session.
const AGAIN: i64 = 3_600_000;

pub(super) struct Tracker {
    days: Days,
    app: String,
    system: String,
    /// When the process started, until the first frame and the first content are drawn.
    start: Option<SystemTime>,
    drawn: bool,
    /// The frame being drawn began here: an opening is timed from the first frame that shows it.
    began: Instant,
    place: Option<Place>,
    opening: Option<(Timing, Instant)>,
    /// Where the list on screen was, and when it last moved.
    scroll: Option<(f32, Option<Instant>)>,
    dirty: bool,
    sending: bool,
    /// The day, sign-in and time of the last attempt to send.
    tried: Option<(String, u64, i64)>,
}

#[derive(Clone, PartialEq)]
enum Place {
    Home,
    Channel(channel::Place),
    Thread(u64),
    System,
    /// A screen with no figure of its own.
    Other(u64),
}

impl Place {
    fn on(&self, st: &State) -> bool {
        match (self, st.top()) {
            (Place::Home, Screen::Home(_)) | (Place::System, Screen::System(_)) => true,
            (Place::Channel(p), Screen::Channel(c)) => match (p, &c.place) {
                // A channel shown by another name is still the same one.
                (channel::Place::Channel(a, _), channel::Place::Channel(b, _)) => a == b,
                (a, b) => a == b,
            },
            (Place::Thread(id), Screen::Thread(t)) => *id == t.id,
            (
                Place::Other(_),
                Screen::Home(_) | Screen::System(_) | Screen::Channel(_) | Screen::Thread(_),
            ) => false,
            (Place::Other(id), _) => id == st.nav.top(),
            _ => false,
        }
    }

    fn of(st: &State) -> Self {
        match st.top() {
            Screen::Home(_) => Place::Home,
            Screen::System(_) => Place::System,
            Screen::Channel(c) => Place::Channel(c.place.clone()),
            Screen::Thread(t) => Place::Thread(t.id),
            _ => Place::Other(*st.nav.top()),
        }
    }

    fn timing(&self) -> Option<Timing> {
        Some(match self {
            Place::Home => Timing::Home,
            Place::Channel(channel::Place::Role(_)) => Timing::Direct,
            Place::Channel(_) => Timing::Channel,
            Place::Thread(_) => Timing::Thread,
            Place::System => Timing::System,
            Place::Other(_) => return None,
        })
    }
}

/// Whether the screen on top shows what was read for it.
fn ready(st: &State) -> bool {
    match st.top() {
        Screen::Home(_) => home::nav_now(st).is_some(),
        Screen::Channel(c) => matches!(c.read, channel::Read::Ready),
        Screen::Thread(t) => matches!(t.read, thread::Read::Ready(_)),
        Screen::System(s) => matches!(s.read, system::Read::Ready(_)),
        _ => false,
    }
}

/// How far down the list on top is, once it is laid out.
fn position(st: &State) -> Option<f32> {
    match st.top() {
        Screen::Home(h) => Some(h.pull.get()),
        Screen::Channel(c) => c.reach.get().map(|[y, _]| y),
        Screen::Thread(_) => thread::measure_position(st).map(|p| p.offset[1]),
        _ => None,
    }
}

/// Only the owner's own use of the installed app: no measuring run, which moves by itself, no
/// copy of a data directory, and no developer's build.
pub(super) fn wanted(flags: &crate::flags::Flags) -> bool {
    !flags.measure_app
        && flags.measure.is_none()
        && flags.data_dir.is_none()
        && (cfg!(test)
            || (cfg!(any(target_os = "macos", target_os = "ios")) && !cfg!(debug_assertions)))
}

fn process_start() -> Option<SystemTime> {
    // iOS may start the process long before the owner opens the app, and says so here.
    if std::env::var_os("ActivePrewarm").is_some() {
        return None;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        crate::platform::process_start::process_start()
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        None
    }
}

/// The device's own calendar day.
fn today(st: &State) -> String {
    let t = (st.device.zone)((st.device.now)());
    format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)
}

impl Tracker {
    pub(super) fn new(st: &State) -> Self {
        Self {
            days: Days::load(&st.prefs),
            app: st.device.info.version.clone(),
            system: if cfg!(test) {
                "15.0".into()
            } else {
                crate::ended::probe::os().unwrap_or_default()
            },
            start: process_start(),
            drawn: false,
            began: Instant::now(),
            place: None,
            opening: None,
            scroll: None,
            dirty: false,
            sending: false,
            tried: None,
        }
    }

    fn timing(&mut self, st: &State, kind: Timing, took: Duration) {
        self.timing_day(&today(st), kind, took);
    }

    fn timing_day(&mut self, day: &str, kind: Timing, took: Duration) {
        if took > LONGEST {
            return;
        }
        // To a tenth of a millisecond, which also keeps the saved samples short.
        let ms = (took.as_secs_f64() * 10_000.0).round() / 10.0;
        self.days.timing(day, kind, ms);
        self.days.versions(day, &self.app, &self.system);
        self.dirty = true;
    }

    fn drawn(&mut self, st: &State, wall: SystemTime, clock: Instant) {
        if st.hidden {
            self.gone();
            return;
        }
        let since = |start: Option<SystemTime>| start.and_then(|s| wall.duration_since(s).ok());
        if !self.drawn {
            self.drawn = true;
            if let Some(took) = since(self.start) {
                self.timing(st, Timing::Start, took);
            }
        }
        let same = self.place.as_ref().is_some_and(|p| p.on(st));
        if !same {
            let place = Place::of(st);
            // The place the app starts on is the start's content, not an opening.
            self.opening = (self.place.is_some() && self.start.is_none())
                .then(|| place.timing().map(|kind| (kind, self.began)))
                .flatten();
            self.place = Some(place);
            self.scroll = None;
        }
        // Waiting for the owner to sign in, or to give an address, is not the app being slow.
        if st.signin.open || matches!(self.place, Some(Place::Other(_))) {
            self.start = None;
            self.opening = None;
        }
        if (self.start.is_some() || self.opening.is_some()) && ready(st) {
            if let Some(took) = since(self.start.take()) {
                self.timing(st, Timing::Content, took);
            }
            if let Some((kind, began)) = self.opening.take() {
                self.timing(st, kind, clock.saturating_duration_since(began));
            }
        }
        self.scrolled(st, clock);
    }

    /// Counts a frame when the list moved in it and in the one before.
    fn scrolled(&mut self, st: &State, clock: Instant) {
        self.scroll_at(position(st), || today(st), clock);
    }

    fn scroll_at(&mut self, position: Option<f32>, day: impl FnOnce() -> String, clock: Instant) {
        let Some(now) = position else {
            self.scroll = None;
            return;
        };
        let (was, moved) = self.scroll.unwrap_or((now, None));
        if (now - was).abs() <= 0.5 {
            self.scroll = Some((was, None));
            return;
        }
        self.scroll = Some((now, Some(clock)));
        if let Some(gap) = moved.map(|at| clock.saturating_duration_since(at))
            && gap <= PAUSE
        {
            let day = day();
            self.days.scroll_frame(&day, gap.as_secs_f64() * 1000.0);
            self.days.versions(&day, &self.app, &self.system);
            self.dirty = true;
        }
    }

    /// Off screen, what was being timed no longer shows how fast the app is.
    fn gone(&mut self) {
        self.start = None;
        self.opening = None;
        self.scroll = None;
    }
}

/// A frame begins.
pub(super) fn frame(st: &mut State) {
    #[cfg(any(target_os = "ios", test))]
    flush(st);
    if let Some(t) = &mut st.speed {
        t.get_mut().began = Instant::now();
    }
}

/// A frame was drawn and handed to the system, which is not yet seen on the display.
pub(super) fn drawn(st: &State) {
    if let Some(t) = &st.speed {
        t.borrow_mut().drawn(st, SystemTime::now(), Instant::now());
    }
}

/// On iOS Rune calls this after the first frame actually drawn.
#[cfg(any(target_os = "ios", test))]
pub(super) fn ios_ready(st: &State, wall: SystemTime, clock: Instant) {
    if let Some(t) = &st.speed {
        t.borrow_mut().drawn(st, wall, clock);
    }
    if let Some(frames) = &st.speed_frames {
        frames.borrow_mut().ready = true;
    }
}

/// The app went off screen, where iOS may end it with no further word.
pub(super) fn hidden(st: &mut State) {
    #[cfg(any(target_os = "ios", test))]
    flush(st);
    if let Some(t) = &mut st.speed {
        t.get_mut().gone();
    }
    save(st);
}

/// The system's daily reports arrived. They count on the day under way, whatever period they
/// cover, and are saved at once: the system gives each once, often with the app off screen.
pub(super) fn reported(st: &mut State, reports: &[Report]) {
    let day = today(st);
    if let Some(t) = st.speed.as_mut().map(RefCell::get_mut) {
        for report in reports {
            if t.days.report(&day, report) {
                t.days.versions(&day, &t.app, &t.system);
                t.dirty = true;
            }
        }
    }
    save(st);
}

/// Saves what is new. One that fails is tried again at the next save.
pub(super) fn save(st: &mut State) {
    #[cfg(any(target_os = "ios", test))]
    flush(st);
    if let Some(t) = st.speed.as_mut().map(RefCell::get_mut)
        && t.dirty
    {
        t.dirty = t.days.save(&mut st.prefs).is_err();
    }
}

/// Sends the days that are over, when signed in and any wait. It goes past `run`, whose line
/// about a write that waits for an update is for the owner's own writes.
pub(super) fn send(st: &mut State) {
    let signed = signin::signed(st);
    let (Some(origin), Some(handle)) = (st.kept(), st.handle.clone()) else {
        return;
    };
    if signed == 0 || st.signin.ended() || st.signin.restoring() || st.speed.is_none() {
        return;
    }
    let (today, now) = (today(st), (st.device.now)());
    let device = if st.device.phone { "iphone" } else { "mac" };
    let fetch = Arc::clone(&st.fetch);
    let Some(t) = st.speed.as_mut().map(RefCell::get_mut) else {
        return;
    };
    let lately = t.tried.as_ref().is_some_and(|(day, by, at)| {
        *day == today && *by == signed && (0..AGAIN).contains(&(now - at))
    });
    if t.sending || lately || !t.days.waiting(&today) {
        return;
    }
    t.tried = Some((today.clone(), signed, now));
    let mut days = t.days.clone();
    let (app, system) = (t.app.clone(), t.system.clone());
    t.sending = rune::task::spawn("speed", move || {
        let taken = days.send(&*fetch, &origin, &today, device, &app, &system);
        handle.update(move |st, _| {
            if let Some(t) = st.speed.as_mut().map(RefCell::get_mut) {
                t.sending = false;
                t.days.accepted(&taken);
                t.dirty |= !taken.is_empty();
            }
            save(st);
        });
        #[cfg(test)]
        super::posted::bump();
    })
    .is_ok();
}

#[cfg(test)]
mod tests;
