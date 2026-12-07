//! The app's screens: the address field at first launch, and a placeholder Home after it
//! (D-293-1); the About sheet over either, and Home's warning that the profile ends (D-295-1).

use std::sync::Arc;

use rune::prefs::Prefs;
use rune::{App, AppHandle, AppSpec, Cx, El, MenuItem, TextEdit, Tx, col, row, text};
use rune_kit::{Button, ButtonVariant, Dialog, Kit, TextInput};

use crate::address;
use crate::bundle::{self, Info};
use crate::client::{self, Fetch, Http, Nav, ReadError};
use crate::profile::{self, Profile};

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
}

impl Device {
    /// This device: its platform and the profile in the app's own bundle.
    pub fn this() -> Device {
        Device {
            phone: cfg!(target_os = "ios"),
            profile: profile::embedded(),
            info: bundle::embedded(),
            now: profile::now_ms,
        }
    }
}

pub struct State {
    fetch: Arc<dyn Fetch>,
    prefs: Prefs,
    device: Device,
    /// The About sheet is open.
    pub about: bool,
    /// Lands the answer of a read made off the UI thread. `None` only in a `--snap` run.
    handle: Option<AppHandle<State>>,
    /// Bumped by every read; an answer to an older one changes nothing.
    attempt: u64,
    /// Reads whose answer has arrived, stale or not; lets a test wait for one.
    #[cfg(test)]
    pub landed: u32,
    pub screen: Screen,
}

// One screen is held at a time; its size does not matter.
#[allow(clippy::large_enum_variant)]
pub enum Screen {
    Field(Field),
    Home(Home),
}

pub struct Field {
    pub edit: TextEdit,
    /// The one line under the field.
    pub error: Option<String>,
    /// A typed origin is being checked.
    pub checking: bool,
}

pub struct Home {
    pub origin: String,
    pub read: Read,
}

pub enum Read {
    Loading,
    Ready(Nav),
    Failed,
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
            Some(origin) => Screen::Home(Home {
                origin,
                read: Read::Loading,
            }),
            None => Screen::Field(Field {
                edit: TextEdit::new(""),
                error: None,
                checking: false,
            }),
        };
        State {
            fetch,
            prefs,
            device,
            about: false,
            handle,
            attempt: 0,
            #[cfg(test)]
            landed: 0,
            screen,
        }
    }

    /// The origin kept from the last address that passed.
    pub fn kept(&self) -> Option<String> {
        self.prefs.get(ORIGIN)
    }
}

/// The field's submit: checks the typed address and reads the nav from it.
pub fn submit(st: &mut State, _: &mut Tx) {
    let Screen::Field(field) = &mut st.screen else {
        return;
    };
    if field.checking {
        return;
    }
    match address::origin(&field.edit.text) {
        Err(line) => field.error = Some(line.to_owned()),
        Ok(origin) => {
            field.checking = true;
            field.error = None;
            read_nav(st, origin, checked);
        }
    }
}

fn checked(st: &mut State, origin: String, answer: Result<Nav, ReadError>) {
    let Screen::Field(field) = &mut st.screen else {
        return;
    };
    field.checking = false;
    match answer {
        Ok(nav) => {
            let before: Option<String> = st.prefs.get(ORIGIN);
            if let Err(e) = st.prefs.set(ORIGIN, &origin) {
                // Prefs holds a value that failed to save for this run: put the old one back, so
                // the kept origin is the one that will still be there at the next launch.
                eprintln!("yard: {e}");
                let _ = match before {
                    Some(old) => st.prefs.set(ORIGIN, &old),
                    None => st.prefs.remove(ORIGIN),
                };
                field.error = Some("Could not save the address".into());
                return;
            }
            st.screen = Screen::Home(Home {
                origin,
                read: Read::Ready(nav),
            });
        }
        Err(ReadError::NoAnswer) => field.error = Some(format!("Could not reach Yard at {origin}")),
        Err(ReadError::NotYard) => field.error = Some("That address did not answer as Yard".into()),
    }
}

/// Home's read of the nav, again.
pub fn refresh(st: &mut State) {
    let Screen::Home(home) = &mut st.screen else {
        return;
    };
    home.read = Read::Loading;
    let origin = home.origin.clone();
    read_nav(st, origin, |st, _, answer| {
        if let Screen::Home(home) = &mut st.screen {
            home.read = answer.map_or(Read::Failed, Read::Ready);
        }
    });
}

/// The field, holding the kept origin. The kept origin changes only when a new one passes.
pub fn change_address(st: &mut State) {
    st.attempt += 1;
    let kept = st.kept().unwrap_or_default();
    st.screen = Screen::Field(Field {
        edit: TextEdit::new(kept),
        error: None,
        checking: false,
    });
}

/// Opens the About sheet: from the app's menu on the Mac, from Home's foot on the iPhone, and
/// from Home's warning.
pub fn open_about(st: &mut State) {
    st.about = true;
}

/// Reads `GET <origin>/api/nav` off the UI thread and lands the answer with `done`, unless
/// another read has started since.
fn read_nav(st: &mut State, origin: String, done: fn(&mut State, String, Result<Nav, ReadError>)) {
    st.attempt += 1;
    let attempt = st.attempt;
    let Some(handle) = st.handle.clone() else {
        return;
    };
    let fetch = Arc::clone(&st.fetch);
    let work_origin = origin.clone();
    let spawned = rune::task::spawn("read nav", move || {
        let answer = client::nav(&*fetch, &work_origin);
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

fn field_view(field: &Field, k: &Kit) -> El {
    let input = TextInput::new(&field.edit)
        .placeholder("yard.example.ts.net")
        .label("Console address")
        .width(None)
        .invalid(field.error.is_some())
        .read_only(field.checking)
        .on_edit(|st: &mut State| match &mut st.screen {
            Screen::Field(field) => &mut field.edit,
            Screen::Home(_) => unreachable!("the field is drawn only on its screen"),
        })
        .on_submit(submit)
        .build(k)
        .key("address");
    let connect = Button::new(if field.checking {
        "Connecting"
    } else {
        "Connect"
    })
    .variant(ButtonVariant::Contrast)
    .disabled(field.checking)
    .on_press_tx(submit)
    .build(k)
    .key("connect");
    let mut page = col()
        .w_full()
        .max_w(420.0)
        .gap(12.0)
        .child(text("Yard").font(k.ty.body_medium).color(k.c.text_base))
        .child(
            text("The console's address")
                .font(k.ty.ui)
                .color(k.c.text_muted),
        )
        .child(input)
        .child(connect);
    if let Some(error) = &field.error {
        page = page.child(
            text(error.clone())
                .font(k.ty.ui)
                .color(k.c.text_base)
                .key("field-error"),
        );
    }
    col()
        .key("field")
        .w_full()
        .h_full()
        .padding(24.0)
        .center()
        .child(page)
}

fn home_view(home: &Home, device: &Device, k: &Kit) -> El {
    let bar = row()
        .w_full()
        .h(48.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .child(
            text("Home")
                .font(k.ty.body_medium)
                .color(k.c.text_base)
                .grow(1.0),
        )
        .child(
            text(home.origin.clone())
                .font(k.ty.small)
                .color(k.c.text_faint)
                .truncate()
                .key("home-origin"),
        );
    let body = match &home.read {
        Read::Loading => col().child(
            text("Loading")
                .font(k.ty.ui)
                .color(k.c.text_muted)
                .key("home-loading"),
        ),
        Read::Ready(nav) => col()
            .gap(6.0)
            .child(
                text(format!("Needs you: {}", nav.needs_you))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .key("needs-you"),
            )
            .child(
                text(format!("Merged today: {}", nav.merged_today))
                    .font(k.ty.ui)
                    .color(k.c.text_muted),
            ),
        Read::Failed => col()
            .gap(12.0)
            .child(
                text(format!("Could not reach Yard at {}", home.origin))
                    .font(k.ty.ui)
                    .color(k.c.text_base)
                    .key("home-error"),
            )
            .child(
                row()
                    .gap(8.0)
                    .child(
                        Button::new("Try again")
                            .on_press(refresh)
                            .build(k)
                            .key("try-again"),
                    )
                    .child(
                        Button::new("Change address")
                            .variant(ButtonVariant::Ghost)
                            .on_press(change_address)
                            .build(k)
                            .key("change-address"),
                    ),
            ),
    };
    let mut page = col().key("home").w_full().h_full().child(bar);
    // One fixed line above the rest, which cannot be dismissed: an ended profile is an app that
    // no longer launches.
    if let Some(line) = profile::warning(device.profile, (device.now)()) {
        page = page.child(
            row().w_full().px(16.0).pt(8.0).child(
                Button::new(line)
                    .variant(ButtonVariant::Warning)
                    .on_press(open_about)
                    .build(k)
                    .key("profile-warning"),
            ),
        );
    }
    page = page.child(body.w_full().px(16.0).pt(8.0).grow(1.0));
    if device.phone {
        page = page.child(
            row().w_full().px(16.0).pb(8.0).child(
                Button::new("About")
                    .variant(ButtonVariant::Ghost)
                    .on_press(open_about)
                    .build(k)
                    .key("about-row"),
            ),
        );
    }
    page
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
    if let Some(p) = profile::about_line(st.device.profile, (st.device.now)()) {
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
    let page = match &st.screen {
        Screen::Field(field) => field_view(field, &k),
        Screen::Home(home) => home_view(home, &st.device, &k),
    };
    let body = col()
        .key("screen")
        .w_full()
        .h_full()
        .pt(top)
        .pr(right)
        .pb(bottom)
        .pl(left)
        .fill(k.c.bg_base)
        .child(page);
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
            ready.update(|st, _| refresh(st));
            keep_clock_fresh(clock.clone());
        })
}
