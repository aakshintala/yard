//! The app's screens: the list of them, the stack of open ones, and the choice of which to draw.
//! Each screen is a file of its own under `src/ui/`. The About sheet opens over any of them, and
//! Home shows the warning that the profile ends (D-295-1).

use std::sync::Arc;

use rune::prefs::Prefs;
use rune::{App, AppHandle, AppSpec, Cx, El, MenuItem, col, text};
use rune_kit::{Dialog, Kit};

use crate::bundle::{self, Info};
use crate::client::{Fetch, Http, ReadError};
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
    };
}

screens! {
    Field: field,
    Home: home,
    Stub: stub,
}

/// The app's identifier: where its settings are kept.
pub const APP_ID: &str = "dev.yard.app";
/// The settings key of the kept origin.
const ORIGIN: &str = "origin";

/// What the app knows of the device it runs on.
#[derive(Clone)]
pub struct Device {
    /// The iPhone, where About opens from a row at the foot of Home; on the Mac it opens from the
    /// app's menu.
    pub phone: bool,
    /// The profile the app was installed with.
    pub profile: Profile,
    /// The version and commit the app's bundle records.
    pub info: Info,
    /// The clock, in milliseconds since 1970 UTC.
    pub now: fn() -> i64,
    /// The time zone its days are read in.
    pub zone: profile::Zone,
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
        }
    }
}

pub struct State {
    fetch: Arc<dyn Fetch>,
    prefs: Prefs,
    /// Lands the answer of a read made off the UI thread. `None` only in a `--snap` run.
    handle: Option<AppHandle<State>>,
    device: Device,
    /// The About sheet is open.
    pub about: bool,
    /// Bumped by every read; an answer to an older one changes nothing.
    attempt: u64,
    /// Reads whose answer has arrived, stale or not; lets a test wait for one.
    #[cfg(test)]
    pub landed: u32,
    /// The open screens, the one drawn last. Never empty.
    stack: Vec<Screen>,
}

impl State {
    /// The field when no origin is kept, else Home with the kept origin, unchecked.
    pub fn new(
        fetch: Arc<dyn Fetch>,
        prefs: Prefs,
        device: Device,
        handle: Option<AppHandle<State>>,
    ) -> State {
        let screen = match prefs.get::<String>(ORIGIN) {
            Some(origin) => Screen::Home(home::Home::loading(origin)),
            None => Screen::Field(field::Field::new("")),
        };
        State {
            fetch,
            prefs,
            handle,
            device,
            about: false,
            attempt: 0,
            #[cfg(test)]
            landed: 0,
            stack: vec![screen],
        }
    }

    /// The origin kept from the last address that passed.
    pub fn kept(&self) -> Option<String> {
        self.prefs.get(ORIGIN)
    }

    /// The screen drawn.
    pub fn top(&self) -> &Screen {
        self.stack.last().expect("the stack is never empty")
    }

    pub fn top_mut(&mut self) -> &mut Screen {
        self.stack.last_mut().expect("the stack is never empty")
    }

    /// How many screens are open.
    pub fn depth(&self) -> usize {
        self.stack.len()
    }
}

/// Opens `screen` over the one drawn; [`back`] returns to it.
pub fn push(st: &mut State, screen: Screen) {
    st.stack.push(screen);
}

/// Closes the screen drawn and returns to the one that opened it. Does nothing at the bottom.
pub fn back(st: &mut State) {
    if st.stack.len() > 1 {
        st.stack.pop();
    }
}

/// Closes every screen and opens `screen` alone, with nothing to go back to.
pub fn reset(st: &mut State, screen: Screen) {
    st.stack = vec![screen];
}

/// Opens the About sheet: from the app's menu on the Mac, from Home's foot on the iPhone, and
/// from Home's warning.
pub fn open_about(st: &mut State) {
    st.about = true;
}

/// Makes a read off the UI thread with `get`, given the origin, and lands the answer with
/// `done`, unless another read has started since.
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
    let spawned = rune::task::spawn("read", move || {
        let answer = get(&*fetch, &work_origin);
        handle.update(move |st, _| {
            #[cfg(test)]
            {
                st.landed += 1;
            }
            if st.attempt == attempt {
                done(st, work_origin, answer);
            }
        });
    });
    if spawned.is_err() {
        done(st, origin, Err(ReadError::NoAnswer));
    }
}

/// The About sheet: the app's version, the commit it was built from, and the day its profile
/// ends.
fn about_sheet(st: &State, k: &Kit, width: f32, layer: &mut Vec<El>) {
    let line = |s: String, key: &str| text(s).font(k.ty.ui).color(k.c.text_base).key(key);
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

pub fn view(st: &State, cx: &mut Cx<State>) -> El {
    let k = Kit::neutral(cx.system_dark());
    let [top, right, bottom, left] = cx.safe_area();
    let body = col()
        .key("screen")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(k.c.bg_base)
        .child(draw(st.top(), &k, st.depth() > 1, &st.device));
    let mut layer = Vec::new();
    about_sheet(st, &k, cx.window_size().0, &mut layer);
    rune_kit::root(body, layer)
}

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

/// The app on `device`, reading through `fetch` and keeping its origin in `prefs`.
pub fn app(fetch: Arc<dyn Fetch>, prefs: Prefs, device: Device) -> App<State> {
    let spec = AppSpec::<State> {
        min_size: Some((320.0, 480.0)),
        ..AppSpec::new("Yard", (1100.0, 720.0), launch, view)
    };
    let mut app = App::new(spec);
    if cfg!(target_os = "macos") {
        app = app.menu_item(MenuItem::about("About Yard", |st: &mut State, _| {
            open_about(st)
        }));
    }
    let handle = app.handle();
    let ready = handle.clone();
    let clock = handle.clone();
    app.init(move || State::new(fetch, prefs, device, Some(handle)))
        // A kept origin goes straight to Home, which reads once the first frame is up.
        .on_ready(move |_| {
            ready.update(|st, _| home::refresh(st));
            keep_clock_fresh(clock.clone());
        })
}
