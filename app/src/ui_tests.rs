//! Each screen rendered with no window, from the console's fixtures, and compared with the
//! drawing kept in `screens/`. `UPDATE_SCREENS=1 cargo test` rewrites the kept drawings.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use rune::prefs::Prefs;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::bundle::Info;
use crate::client::{Answer, Fetch, NoAnswer};
use crate::fixtures::Fake;
use crate::profile::Profile;
use crate::ui::home::Read;
use crate::ui::stub::Stub;
use crate::ui::{self, Device, Screen, State};

pub(crate) const PHONE: (f32, f32) = (390.0, 844.0);
pub(crate) const MAC: (f32, f32) = (1100.0, 720.0);
pub(crate) const KEPT: &str = "https://yard.example.ts.net";

pub(crate) const DAY: i64 = 86_400_000;
/// The tests' clock: 2026-12-02 12:00:00 UTC.
const NOW: i64 = 1_796_212_800_000;

/// The tests' time zone, whatever the host's is.
fn utc(ms: i64) -> rune::LocalTime {
    rune::LocalTime::at_offset(ms, 0)
}

/// The device a size stands for, with `profile` and the tests' clock.
fn device(size: (f32, f32), profile: Profile) -> Device {
    Device {
        phone: size == PHONE,
        profile,
        info: Info {
            version: "7.8.9".into(),
            commit: Some("abc123def456".into()),
        },
        now: || NOW,
        zone: utc,
    }
}

pub(crate) fn runtime(fake: &Arc<Fake>, prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
    runtime_with(fake, prefs, device(size, Profile::None), size)
}

fn runtime_with(
    fake: &Arc<Fake>,
    prefs: Prefs,
    device: Device,
    size: (f32, f32),
) -> Runtime<State> {
    let mut rt =
        ui::app(Arc::clone(fake) as _, prefs, device).headless_runtime(size, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

pub(crate) fn kept(origin: &str) -> Prefs {
    let mut prefs = Prefs::memory();
    prefs.set("origin", origin).unwrap();
    prefs
}

/// Reads the state.
pub(crate) fn read<T: 'static>(rt: &mut Runtime<State>, f: impl FnOnce(&State) -> T) -> T {
    let mut out = None;
    rt.update(|st, _| out = Some(f(st)));
    out.unwrap()
}

/// Draws frames until `done` holds: a read runs off the UI thread and lands on a frame.
pub(crate) fn until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    let start = Instant::now();
    loop {
        rt.frame(1.0 / 60.0);
        if read(rt, &done) {
            rt.frame(1.0 / 60.0);
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the read never landed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

pub(crate) fn field_settled(st: &State) -> bool {
    !matches!(st.top(), Screen::Field(f) if f.checking)
}

pub(crate) fn home_settled(st: &State) -> bool {
    !matches!(st.top(), Screen::Home(h) if matches!(h.read, Read::Loading))
}

pub(crate) fn press(rt: &mut Runtime<State>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
}

/// Types into the address field as a person does: presses it, deletes what it holds, and
/// sends each character as a key.
pub(crate) fn type_address(rt: &mut Runtime<State>, typed: &str) {
    rt.click("address");
    rt.frame(1.0 / 60.0);
    let held = read(rt, |st| match st.top() {
        Screen::Field(f) => f.edit.text.chars().count(),
        _ => 0,
    });
    press(rt, Key::End);
    for _ in 0..held {
        press(rt, Key::Backspace);
    }
    for c in typed.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

pub(crate) fn texts(rt: &Runtime<State>) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text)
        .filter(|t| !t.is_empty())
        .collect()
}

pub(crate) fn has(rt: &Runtime<State>, key: &str) -> bool {
    rt.find(key).is_some()
}

/// The colour of the pixels in `rect` (points) that is most common, and the one furthest from
/// it, each as `#rrggbb` rounded to steps of 0x20 so that the edge of a glyph, which differs by
/// a shade between rasterisers, does not show. Text drawn in the colour of what is behind it has
/// the same colour for both.
fn colours(w: u32, h: u32, rgba: &[u8], scale: f32, rect: [f32; 4]) -> String {
    let [x, y, rw, rh] = rect.map(|v| v * scale);
    let (x0, y0) = (x.floor().max(0.0) as u32, y.floor().max(0.0) as u32);
    let (x1, y1) = (
        ((x + rw).ceil() as u32).min(w),
        ((y + rh).ceil() as u32).min(h),
    );
    let mut seen: std::collections::BTreeMap<[u8; 3], u32> = Default::default();
    for py in y0..y1 {
        for px in x0..x1 {
            let i = ((py * w + px) * 4) as usize;
            *seen.entry([rgba[i], rgba[i + 1], rgba[i + 2]]).or_default() += 1;
        }
    }
    let Some((&bg, _)) = seen.iter().max_by_key(|(_, n)| **n) else {
        return "empty".into();
    };
    let apart = |c: &[u8; 3]| -> i32 { (0..3).map(|i| (c[i] as i32 - bg[i] as i32).abs()).sum() };
    let ink = seen.keys().max_by_key(|c| apart(c)).copied().unwrap_or(bg);
    let hex = |c: [u8; 3]| {
        let [r, g, b] = c.map(|v| (v as u32 + 0x10).min(0xff) & !0x1f);
        format!("#{r:02x}{g:02x}{b:02x}")
    };
    format!("bg={} ink={}", hex(bg), hex(ink))
}

/// The drawing of a screen and any sheet over it: each keyed element of the app and each text,
/// with where it sits and the colours rendered there, in tree order.
fn drawing(rt: &mut Runtime<State>) -> String {
    const KEYS: &[&str] = &[
        "field",
        "address",
        "connect",
        "field-error",
        "home",
        "home-origin",
        "home-loading",
        "needs-you",
        "home-error",
        "try-again",
        "change-address",
        "profile-warning",
        "about-row",
        "about",
        "about-version",
        "about-commit",
        "about-profile",
        "stub",
        "back",
        "stub-name",
    ];
    // The kit's root holds the screen and, over it, any sheet.
    let screen = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("kit-root"))
        .expect("the kit's root is keyed")
        .rect;
    let (w, h, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = w as f32 / screen[2];
    let mut out = String::new();
    for e in rt.elements().into_iter().filter(|e| !e.exiting) {
        let key = e.key.as_deref().filter(|k| KEYS.contains(k));
        let text = e.text.as_deref().filter(|t| !t.is_empty());
        if key.is_none() && text.is_none() {
            continue;
        }
        let [x, y, rw, rh] = e.rect.map(f32::round);
        out += &format!(
            "{} {:?} {x} {y} {rw} {rh} {}",
            key.unwrap_or("-"),
            text.unwrap_or(""),
            colours(w, h, &rgba, scale, e.rect)
        );
        if let Some(label) = &e.label {
            out += &format!(" label={label:?}");
        }
        out.push('\n');
    }
    out
}

pub(crate) fn compare(rt: &mut Runtime<State>, name: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("screens")
        .join(format!("{name}.txt"));
    // Let what fades in finish, so the drawing holds the colours the screen settles on.
    for _ in 0..60 {
        if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
            break;
        }
    }
    let now = drawing(rt);
    if std::env::var_os("UPDATE_SCREENS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &now).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "no kept drawing at {}; run with UPDATE_SCREENS=1",
            path.display()
        )
    });
    assert_eq!(now, kept, "{name} differs from {}", path.display());
}

#[test]
fn first_launch_shows_the_field() {
    for (size, name) in [(PHONE, "field-phone"), (MAC, "field-mac")] {
        let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), size);
        assert!(has(&rt, "address") && has(&rt, "connect"));
        assert!(!has(&rt, "home"));
        compare(&mut rt, name);
    }
}

#[test]
fn a_good_origin_is_kept_and_home_shows() {
    let fake = Arc::new(Fake::console());
    for (size, name) in [(PHONE, "home-phone"), (MAC, "home-mac")] {
        let mut rt = runtime(&fake, Prefs::memory(), size);
        type_address(&mut rt, " Yard.example.ts.net/threads/4?x#y ");
        rt.click("connect");
        until(&mut rt, field_settled);
        assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
        assert!(has(&rt, "home"), "{:?}", texts(&rt));
        assert!(texts(&rt).contains(&"Needs you: 3".to_owned()));
        compare(&mut rt, name);
    }
    assert!(
        fake.asked()
            .iter()
            .all(|url| url == "https://yard.example.ts.net/api/nav"),
        "{:?}",
        fake.asked()
    );
}

#[test]
fn http_is_refused_at_the_field() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, Prefs::memory(), PHONE);
    type_address(&mut rt, "http://yard.example.ts.net");
    rt.click("connect");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"The address must start with https".to_owned()));
    assert!(fake.asked().is_empty(), "nothing is fetched");
    assert_eq!(read(&mut rt, State::kept), None);
    compare(&mut rt, "field-http-phone");
}

#[test]
fn no_answer_stays_on_the_field() {
    let mut rt = runtime(&Arc::new(Fake::silent()), Prefs::memory(), PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    rt.click("connect");
    until(&mut rt, field_settled);
    assert!(texts(&rt).contains(&format!("Could not reach Yard at {KEPT}")));
    assert!(
        texts(&rt).contains(&"yard.example.ts.net".to_owned()),
        "what was typed stays"
    );
    assert_eq!(read(&mut rt, State::kept), None);
    compare(&mut rt, "field-no-answer-phone");
}

#[test]
fn an_answer_that_is_not_yard_stays_on_the_field() {
    for fake in [
        Fake::answering(200, "<html></html>"),
        Fake::answering(404, "{}"),
    ] {
        let mut rt = runtime(&Arc::new(fake), Prefs::memory(), PHONE);
        type_address(&mut rt, "yard.example.ts.net");
        rt.click("connect");
        until(&mut rt, field_settled);
        assert!(texts(&rt).contains(&"That address did not answer as Yard".to_owned()));
        assert!(!has(&rt, "home"));
        assert_eq!(read(&mut rt, State::kept), None);
    }
}

#[test]
fn a_later_launch_goes_straight_to_home() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    assert!(has(&rt, "home") && has(&rt, "home-loading"));
    assert!(fake.asked().is_empty(), "no check before Home");
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    assert!(has(&rt, "needs-you"));
}

#[test]
fn home_that_cannot_read_offers_try_again_and_change_address() {
    let fake = Arc::new(Fake::silent());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    assert!(texts(&rt).contains(&format!("Could not reach Yard at {KEPT}")));
    compare(&mut rt, "home-failed-phone");

    fake.come_back();
    rt.click("try-again");
    until(&mut rt, home_settled);
    assert!(has(&rt, "needs-you"));
}

#[test]
fn a_changed_origin_that_fails_leaves_the_kept_one() {
    let fake = Arc::new(Fake::silent());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt.click("change-address");
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).contains(&KEPT.to_owned()),
        "the field holds the kept origin"
    );

    type_address(&mut rt, "other.example.ts.net");
    rt.click("connect");
    until(&mut rt, field_settled);
    assert!(
        texts(&rt).contains(&"Could not reach Yard at https://other.example.ts.net".to_owned())
    );
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));

    fake.come_back();
    rt.click("connect");
    until(&mut rt, field_settled);
    assert_eq!(
        read(&mut rt, State::kept).as_deref(),
        Some("https://other.example.ts.net")
    );
    assert!(has(&rt, "home"));
}

/// A console whose first read waits at a gate, and answers nothing once let through; every
/// later read is answered at once from the fixtures.
struct GatedFirst {
    reads: AtomicUsize,
    open: Mutex<bool>,
    opened: Condvar,
}

impl GatedFirst {
    fn new() -> GatedFirst {
        GatedFirst {
            reads: AtomicUsize::new(0),
            open: Mutex::new(false),
            opened: Condvar::new(),
        }
    }

    fn let_through(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl Fetch for GatedFirst {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if self.reads.fetch_add(1, Ordering::SeqCst) > 0 {
            return Fake::console().get(url);
        }
        let open = self.open.lock().unwrap();
        let (_open, timeout) = self
            .opened
            .wait_timeout_while(open, Duration::from_secs(10), |open| !*open)
            .unwrap();
        assert!(!timeout.timed_out(), "the gate was never opened");
        Err(NoAnswer)
    }
}

#[test]
fn an_answer_to_an_older_read_does_not_replace_a_newer_one() {
    let gate = Arc::new(GatedFirst::new());
    let mut rt = ui::app(
        Arc::clone(&gate) as _,
        kept(KEPT),
        device(PHONE, Profile::None),
    )
    .headless_runtime(PHONE, Env::new(false, 2.0));
    rt.frame(0.0);
    // The first read is held at the gate; the second is answered at once.
    rt.update(|st, _| ui::home::refresh(st));
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, |st| st.landed == 1);
    assert!(has(&rt, "needs-you"), "the newer read is shown");
    // Let the older read, which found no answer, land after it.
    gate.let_through();
    until(&mut rt, |st| st.landed == 2);
    assert_eq!(gate.reads(), 2);
    assert!(has(&rt, "needs-you"), "{:?}", texts(&rt));
    assert!(!has(&rt, "home-error"));
}

#[test]
fn an_answer_to_a_read_made_before_the_field_opened_changes_nothing() {
    let gate = Arc::new(GatedFirst::new());
    let mut rt = ui::app(
        Arc::clone(&gate) as _,
        kept(KEPT),
        device(PHONE, Profile::None),
    )
    .headless_runtime(PHONE, Env::new(false, 2.0));
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    rt.update(|st, _| ui::field::change_address(st));
    rt.frame(1.0 / 60.0);
    gate.let_through();
    until(&mut rt, |st| st.landed == 1);
    assert!(has(&rt, "address") && !has(&rt, "home"));
}

#[test]
fn a_typed_address_reaches_the_field() {
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    assert!(texts(&rt).contains(&"yard.example.ts.net".to_owned()));
    // Typing again replaces what is held.
    type_address(&mut rt, "other.example.ts.net");
    assert!(texts(&rt).contains(&"other.example.ts.net".to_owned()));
    assert!(!texts(&rt).contains(&"yard.example.ts.net".to_owned()));
}

#[test]
fn enter_in_the_field_connects() {
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    press(&mut rt, Key::Enter);
    until(&mut rt, field_settled);
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
    assert!(has(&rt, "home"));
}

/// Settings that cannot be saved: a file stands where their folder should be.
fn unsavable(tag: &str) -> (Prefs, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("yard-app-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "").unwrap();
    (Prefs::at(blocker.join("prefs.json")), dir)
}

#[test]
fn an_address_that_cannot_be_saved_is_not_kept_and_the_field_stays() {
    let (prefs, dir) = unsavable("first");
    let mut rt = runtime(&Arc::new(Fake::console()), prefs, PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    rt.click("connect");
    until(&mut rt, field_settled);
    assert!(texts(&rt).contains(&"Could not save the address".to_owned()));
    assert!(has(&rt, "address") && !has(&rt, "home"));
    assert_eq!(read(&mut rt, State::kept), None);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_changed_address_that_cannot_be_saved_leaves_the_kept_one() {
    let (mut prefs, dir) = unsavable("changed");
    // Prefs holds a value that failed to save for the run: this stands for the kept origin.
    prefs.set("origin", KEPT).unwrap_err();
    let mut rt = runtime(&Arc::new(Fake::console()), prefs, PHONE);
    rt.update(|st, _| ui::field::change_address(st));
    rt.frame(1.0 / 60.0);
    type_address(&mut rt, "other.example.ts.net");
    rt.click("connect");
    until(&mut rt, field_settled);
    assert!(texts(&rt).contains(&"Could not save the address".to_owned()));
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
    std::fs::remove_dir_all(dir).ok();
}

/// Home, read and settled, on `size` with `profile`.
fn home_with(profile: Profile, size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime_with(&fake, kept(KEPT), device(size, profile), size);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Home, read from the fixtures, at the bottom of the stack.
fn home_ready(size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), size);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

fn version_line() -> String {
    "Version 7.8.9".to_owned()
}

fn commit_line() -> String {
    "Commit abc123def456".to_owned()
}

#[test]
fn about_opens_from_the_foot_of_home_on_the_iphone() {
    let mut rt = home_with(Profile::Ends(NOW + 200 * DAY), PHONE);
    assert!(has(&rt, "about-row"));
    assert!(!has(&rt, "about-version"));
    rt.click("about-row");
    rt.frame(1.0 / 60.0);
    let shown = texts(&rt);
    assert!(shown.contains(&version_line()), "{shown:?}");
    assert!(shown.contains(&commit_line()), "{shown:?}");
    assert!(
        shown.contains(&"Profile ends on 20 Jun 2027".to_owned()),
        "{shown:?}"
    );
    compare(&mut rt, "about-phone");
}

#[test]
fn on_the_mac_about_opens_from_the_menu_not_from_home() {
    let mut rt = home_with(Profile::Ends(NOW + 200 * DAY), MAC);
    assert!(!has(&rt, "about-row"));
    // The menu item's action.
    rt.update(|st, _| ui::open_about(st));
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&version_line()));
    compare(&mut rt, "about-mac");
}

#[test]
fn with_no_profile_about_leaves_the_line_out_and_home_does_not_warn() {
    let mut rt = home_with(Profile::None, PHONE);
    assert!(!has(&rt, "profile-warning"));
    rt.click("about-row");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&version_line()));
    assert!(!has(&rt, "about-profile"));
}

#[test]
fn a_profile_that_cannot_be_read_says_so_and_home_does_not_warn() {
    let mut rt = home_with(Profile::Unreadable, PHONE);
    assert!(!has(&rt, "profile-warning"));
    rt.click("about-row");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Profile: could not be read".to_owned()));
}

#[test]
fn home_warns_from_fourteen_days_before_the_profile_ends() {
    let rt = home_with(Profile::Ends(NOW + 15 * DAY), PHONE);
    assert!(!has(&rt, "profile-warning"));

    let mut rt = home_with(Profile::Ends(NOW + 14 * DAY), PHONE);
    assert!(texts(&rt).contains(&"Profile ends in 14 days".to_owned()));
    compare(&mut rt, "home-profile-ends-phone");
    let mut rt = home_with(Profile::Ends(NOW + 3 * DAY), MAC);
    assert!(texts(&rt).contains(&"Profile ends in 3 days".to_owned()));
    compare(&mut rt, "home-profile-ends-mac");

    let rt = home_with(Profile::Ends(NOW - 2 * DAY), PHONE);
    assert!(texts(&rt).contains(&"Profile ended on 30 Nov 2026".to_owned()));
}

#[test]
fn a_press_on_the_warning_opens_about() {
    let mut rt = home_with(Profile::Ends(NOW + DAY), PHONE);
    assert!(texts(&rt).contains(&"Profile ends tomorrow".to_owned()));
    rt.click("profile-warning");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Profile ends on 3 Dec 2026".to_owned()));
}

static CLOCK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(NOW);

#[test]
fn an_open_home_follows_the_clock_when_it_is_drawn_again() {
    let fake = Arc::new(Fake::console());
    let device = Device {
        phone: true,
        profile: Profile::Ends(NOW + 15 * DAY),
        info: Info::unbundled(),
        now: || CLOCK.load(std::sync::atomic::Ordering::SeqCst),
        zone: utc,
    };
    let mut rt = runtime_with(&fake, kept(KEPT), device, PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    assert!(!has(&rt, "profile-warning"));
    CLOCK.store(NOW + DAY, std::sync::atomic::Ordering::SeqCst);
    // What the periodic tick does: an update that changes nothing but draws again.
    rt.update(|_, _| {});
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Profile ends in 14 days".to_owned()));
}

fn open_stub(rt: &mut Runtime<State>, name: &'static str) {
    rt.update(move |st, _| ui::push(st, Screen::Stub(Stub::new(name))));
    rt.frame(1.0 / 60.0);
}

fn shown_stub(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| match st.top() {
        Screen::Stub(s) => Some(s.name.clone()),
        _ => None,
    })
}

#[test]
fn back_returns_to_the_screen_that_opened_the_stub() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "Settings");
    assert!(has(&rt, "stub") && !has(&rt, "home"));
    assert!(texts(&rt).contains(&"Settings".to_owned()));
    assert!(texts(&rt).contains(&"Not built yet".to_owned()));
    rt.click("back");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "home") && !has(&rt, "stub"));
    assert!(has(&rt, "needs-you"), "Home keeps its read");
    assert_eq!(read(&mut rt, State::depth), 1);
}

#[test]
fn two_stubs_deep_back_goes_one_step_at_a_time() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "A channel");
    open_stub(&mut rt, "A thread");
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A thread"));
    assert_eq!(read(&mut rt, State::depth), 3);
    rt.click("back");
    rt.frame(1.0 / 60.0);
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A channel"));
    assert!(has(&rt, "back"), "Home is under it");
    rt.click("back");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "home") && !has(&rt, "stub"));
    // At the bottom, back does nothing.
    rt.update(|st, _| ui::back(st));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "home"));
    assert_eq!(read(&mut rt, State::depth), 1);
}

#[test]
fn a_stub_draws_its_name_and_a_way_back() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "Settings");
    assert!(has(&rt, "back"));
    compare(&mut rt, "stub-phone");
}

#[test]
fn a_stub_with_nothing_under_it_has_no_back() {
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    rt.update(|st, _| ui::reset(st, Screen::Stub(Stub::new("Settings"))));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "stub") && !has(&rt, "back"));
    assert!(texts(&rt).contains(&"Settings".to_owned()));
    assert!(texts(&rt).contains(&"Not built yet".to_owned()));
}
