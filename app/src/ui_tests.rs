//! Each screen rendered with no window, from the console's fixtures, and compared with the
//! drawing kept in `screens/`. `UPDATE_SCREENS=1 cargo test` rewrites the kept drawings.
//!
//! A drawing holds each text's place and size, so it measures text with nothing taken from the
//! host (see [`headless`]): it is the same file on the Mac and on Linux.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use rune::prefs::Prefs;
use rune::{App, Env, Key, KeyEvent, Mods, Runtime};

use crate::bundle::Info;
use crate::client::{Answer, Fetch, NoAnswer};
use crate::fixtures::Fake;
use crate::flags::Flags;
use crate::profile::Profile;
use crate::ui::home::Read;
use crate::ui::stub::Stub;
use crate::ui::thread::{Read as ThreadRead, tick::is_tick};
use crate::ui::{self, Device, Screen, State};
mod lookup;
pub(crate) use lookup::{click, element, on_screen, shown, tap};

pub(crate) const PHONE: (f32, f32) = (390.0, 844.0);
pub(crate) const MAC: (f32, f32) = (1100.0, 720.0);
pub(crate) const KEPT: &str = "https://yard.example.ts.net";

pub(crate) const DAY: i64 = 86_400_000;
/// The tests' clock: 2026-12-02 12:00:00 UTC.
pub(crate) const NOW: i64 = 1_796_212_800_000;

/// The tests' time zone, whatever the host's is.
fn utc(ms: i64) -> rune::LocalTime {
    rune::LocalTime::at_offset(ms, 0)
}

/// The device a size stands for, with `profile` and the tests' clock.
pub(crate) fn device(size: (f32, f32), profile: Profile) -> Device {
    Device {
        phone: size == PHONE,
        formatting: true,
        new_thread: false,
        profile,
        info: Info {
            version: "7.8.9".into(),
            commit: Some("abc123def456".into()),
            console_host: None,
        },
        now: || NOW,
        zone: utc,
        pane: [size.0, size.1],
        controls: 0.0,
        band: 0.0,
        unsaved: false,
        boxed: Default::default(),
        // Drawn at the device's own size: the Mac's 115% is drawn by `text_size`'s tests and by
        // the access check (`access_tests::check`).
        text_size: 100,
        card: None,
        reduced_motion: false,
    }
}

/// The monospace face the tests measure code with, kept in the repo for tests only
/// (`tests/fonts/`, with its licence). The app's own code face is the system's monospace.
const TEST_MONO: &[u8] = include_bytes!("../tests/fonts/IBMPlexMono-Regular.ttf");

/// `app` with no window, measuring text with nothing taken from the host: no system font is
/// loaded (not for the monospace slot, nor as a fallback for a glyph Inter lacks), the sans slot
/// is Rune's bundled Inter and the mono slot [`TEST_MONO`], and the scale and languages are
/// fixed. Every test's runtime is made here, so the switch is off before any text is laid out.
pub(crate) fn headless(app: App<State>, size: (f32, f32)) -> Runtime<State> {
    rune::text::set_system_fonts(false);
    let mut rt = app.headless_runtime(size, Env::new(false, 2.0));
    let mono = rt.add_font(TEST_MONO);
    let mono = mono.first().expect("the test monospace font loads");
    rt.set_font_families("Inter", mono);
    rt.set_languages(["en-US"]);
    rt
}

pub(crate) fn device_for(size: (f32, f32)) -> Device {
    device(size, Profile::None)
}

pub(crate) fn runtime(fake: &Arc<Fake>, prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
    runtime_with(fake, prefs, device(size, Profile::None), size)
}

/// [`runtime`] with its clock at `now`.
pub(crate) fn runtime_on(
    fake: &Arc<Fake>,
    prefs: Prefs,
    size: (f32, f32),
    now: fn() -> i64,
) -> Runtime<State> {
    let mut device = device(size, Profile::None);
    device.now = now;
    runtime_with(fake, prefs, device, size)
}

fn runtime_with(
    fake: &Arc<Fake>,
    prefs: Prefs,
    device: Device,
    size: (f32, f32),
) -> Runtime<State> {
    let mut rt = headless(ui::app(Arc::clone(fake) as _, prefs, device), size);
    rt.frame(0.0);
    quiet_reads(&mut rt);
    rt
}

/// A read refused for want of a session opens no sign-in sheet in a screen's own test: its
/// fixtures have no session, and the sheet would cover what the test draws. The sign-in tests
/// call `signin::forward` to have it back.
fn quiet_reads(rt: &mut Runtime<State>) {
    rt.update(|st, _| ui::signin::decline(st));
}

/// The app started as `main` starts it: its arguments through `Flags::parse` and `ui::start`.
pub(crate) fn runtime_args(
    fake: &Arc<Fake>,
    args: &[&str],
    device: Device,
    size: (f32, f32),
) -> Runtime<State> {
    let flags = Flags::parse(args.iter().map(std::ffi::OsString::from)).unwrap();
    let mut rt = headless(ui::start(Arc::clone(fake) as _, device, flags), size);
    rt.frame(0.0);
    quiet_reads(&mut rt);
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
#[track_caller]
pub(crate) fn until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    until_within(rt, Duration::from_secs(10), done);
}

/// `until` with its own limit, for a run of several reads on a host busy with the whole suite.
/// A read that never lands fails at the caller's line, with how long it waited.
#[track_caller]
pub(crate) fn until_within(
    rt: &mut Runtime<State>,
    limit: Duration,
    done: impl Fn(&State) -> bool,
) {
    let start = Instant::now();
    loop {
        rt.frame(1.0 / 60.0);
        if read(rt, &done) {
            rt.frame(1.0 / 60.0);
            return;
        }
        let waited = start.elapsed();
        assert!(
            waited < limit,
            "the read never landed in {waited:?} (waited at {})",
            std::panic::Location::caller()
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

/// Home is read and, in a window `width` points wide from 900, the place the Mac opens beside it
/// is open with its own read landed. The beside channel reads on a task of its own: a drawing
/// taken before it lands has the channel's title alone, centred 6 points lower, and no line of
/// counts (t-1040).
pub(crate) fn home_and_beside_settled(width: f32) -> impl Fn(&State) -> bool {
    move |st| {
        home_settled(st)
            && (width < ui::WIDE
                || st.depth() > 1
                    && !matches!(
                        st.top(),
                        Screen::Channel(c) if matches!(c.read, ui::channel::Read::Loading)
                    ))
    }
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
    tap(rt, "address");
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
    on_screen(rt)
        .into_iter()
        .filter_map(|e| e.text)
        .filter(|t| !t.is_empty())
        .collect()
}

/// The empty text of the field keyed `key`, read from the accessibility tree the screen builds
/// (on the input inside the keyed element), so it fails if the view stops passing it on.
pub(crate) fn placeholder(rt: &Runtime<State>, key: &str) -> Option<String> {
    fn inside(node: &rune::rune_json::Value) -> Option<String> {
        match node["placeholder"].as_str() {
            Some(p) => Some(p.to_owned()),
            None => node["children"].as_array()?.iter().find_map(inside),
        }
    }
    fn find(node: &rune::rune_json::Value, key: &str) -> Option<String> {
        if node["key"].as_str() == Some(key) {
            return inside(node);
        }
        node["children"]
            .as_array()?
            .iter()
            .find_map(|c| find(c, key))
    }
    find(&rt.accessibility_json(), key)
}

pub(crate) fn has(rt: &Runtime<State>, key: &str) -> bool {
    element(rt, key).is_some()
}

/// The colour of the pixels in `rect` (points) that is most common, and the one furthest from
/// it, each as `#rrggbb` rounded to steps of 0x20 so that the edge of a glyph, which differs by
/// a shade between rasterisers, does not show. Text drawn in the colour of what is behind it has
/// the same colour for both.
pub(crate) fn colours(w: u32, h: u32, rgba: &[u8], scale: f32, rect: [f32; 4]) -> String {
    let [x, y, rw, rh] = rect.map(|v| v * scale);
    let (x0, y0) = (x.floor().max(0.0) as u32, y.floor().max(0.0) as u32);
    let (x1, y1) = (
        ((x + rw).ceil() as u32).min(w),
        ((y + rh).ceil() as u32).min(h),
    );
    // Counted a run of one colour at a time: a test is built unoptimised, and a map entry per
    // pixel took seconds a drawing (t-949). Most of a row is one colour, so most pixels cost a
    // compare.
    let mut runs: std::collections::HashMap<[u8; 3], u32> = Default::default();
    if x0 < x1 && y0 < y1 {
        for py in y0..y1 {
            let row = &rgba[((py * w + x0) * 4) as usize..((py * w + x1) * 4) as usize];
            let mut run = ([row[0], row[1], row[2]], 0);
            for px in row.as_chunks::<4>().0 {
                let c = [px[0], px[1], px[2]];
                if c != run.0 {
                    *runs.entry(run.0).or_default() += run.1;
                    run = (c, 0);
                }
                run.1 += 1;
            }
            *runs.entry(run.0).or_default() += run.1;
        }
    }
    let seen: std::collections::BTreeMap<[u8; 3], u32> = runs.into_iter().collect();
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

/// The part of `rect` at or below `top`, or none when it is all above: a text scrolled up under
/// the header is checked on what shows of it, and is passed over only when nothing does.
fn below(rect: [f32; 4], top: f32) -> Option<[f32; 4]> {
    let [x, y, w, h] = rect;
    let cut = (top - y).max(0.0);
    (cut < h).then_some([x, y + cut, w, h - cut])
}

/// The drawing of a screen and any sheet over it: each keyed element of the app and each text,
/// with where it sits and the colours rendered there, in tree order.
pub(crate) fn drawing(rt: &mut Runtime<State>) -> String {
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
        "about",
        "about-version",
        "about-commit",
        "about-profile",
        "moved-line",
        "moved-accept",
        "moved-decline",
        "stub",
        "back",
        "stub-name",
        "home-title",
        "home-health",
        "home-settings",
        "home-list",
        "home-bar",
        "bar-home",
        "bar-home-dot",
        "bar-inbox",
        "bar-tickets",
        "home-new",
        "home-tickets",
        "home-system",
        "home-reports",
        "new-channel",
        "new-channel-name",
        "new-channel-scope",
        "new-channel-open",
        "new-channel-line",
        "needs-more",
        "needs",
        "main",
        "rail",
        "side-settings",
        "settings",
        "settings-picture",
        "settings-list",
        "settings-foot",
        "settings-version",
        "settings-yardd",
        "settings-origin",
        "settings-address",
        "text-size",
        "text-size-sample",
        "text-size-steps",
        "text-size-actual",
        "notifications",
        "notifications-off",
        "notifications-turn-on",
        "notifications-settings",
        "notifications-line",
        "notifications-broken",
        "notifications-list",
        "notifications-unread",
        "notifications-said",
        "notifications-twice",
        "notifications-switch-needs_you",
        "notifications-switch-alerts",
        "notifications-switch-replies",
        "notifications-none",
        "notifications-test",
        "notifications-device-1",
        "notifications-device-2",
        "notifications-remove-1",
        "notifications-remove-2",
        "section",
        "setting",
        "setting-value",
        "setting-unit",
        "setting-less",
        "setting-more",
        "setting-choice",
        "setting-add",
        "setting-models",
        "setting-bound",
        "setting-refused",
        "setting-why",
        "setting-set",
        "setting-clear",
        "setting-line",
        "passkey",
        "act",
        "act-why",
        "act-confirm",
        "act-line",
        "picture",
        "picture-now",
        "picture-choose",
        "picture-remove",
        "picture-line",
        "picture-owner",
        "mark-owner",
        "thread",
        "thread-bar",
        "thread-heading",
        "thread-place",
        "thread-rail",
        "channel-shelf",
        "shelf",
        "shelf-body",
        "shelf-close",
        "ticket-put-shelf",
        "thread-more",
        "thread-details",
        "rail-panel",
        "rail-body",
        "thread-top",
        "thread-about",
        "thread-continues",
        "thread-continued-in",
        "thread-posts",
        "thread-loading",
        "thread-error",
        "thread-try-again",
        "reply",
        "send",
        "send-error",
        "new-messages",
        "channel",
        "channel-list",
        "channel-counts",
        "compose",
        "compose-text",
        "compose-send",
        "compose-panel",
        "compose-line",
        "phone-shell",
        "attach-plus",
        "new-replies",
        "bar-search",
        "side-search",
        "search",
        "search-capsule",
        "search-field",
        "chip-kind",
        "chip-in",
        "chip-from",
        "search-list",
        "search-loading",
        "search-empty",
        "search-more",
        "result-30",
        "result-50",
        "result-t-56",
        "find-bar",
        "find-count",
        "needs-recorded",
        "system",
        "system-list",
        "confirm-D-131-1",
        "confirm-D-131-1-yes",
        "confirm-D-131-1-no",
        "confirm-state-D-118-2",
        "question-18",
        "question-34",
        "note-18",
        "form-18",
        "owner-card-60",
        "continue-60",
        "hand-60",
        "dismiss-60",
        "owner-line-60",
        "needs-select",
        "needs-done",
        "inbox-title",
        "inbox-counts",
        "inbox-unread",
        "all-read",
        "unread-50",
        "swipe-215-content",
        "row-line-215",
        "select-215",
        "select-217",
        "dismissed-215",
        "dismissed-217",
        "select-bar",
        "select-line",
        "dismiss-chosen",
        "ticket-block",
        "ticket-rail",
        "ticket-facts",
        "ticket-summary",
        "session",
        "session-facts",
        "session-ticket",
        "session-events",
        "session-notice",
        "session-pruned",
        "session-sign-in",
        "search-sign-in",
        "reports",
        "reports-list",
        "reports-example-yard",
        "reports-example-fiber",
        "reports-week",
        "report",
        "report-body",
        "report-byline",
        "report-verdict",
        "range-week",
        "range-30d",
        "range-90d",
        "week-sentences",
        "chart-flow",
        "chart-flow-box",
        "chart-parks",
        "chart-parks-box",
        "chart-spend",
        "chart-spend-box",
        "week-findings",
        "finding-0",
        "finding-1",
        "finding-2",
        "finding-0-doing",
        "finding-0-body",
        "report-detail-0",
        "report-detail-1",
        "report-detail-0-body",
        "side-tickets",
        "tickets",
        "tickets-title",
        "tickets-tab",
        "tickets-tab-open",
        "tickets-tab-running",
        "tickets-tab-parked",
        "tickets-tab-done",
        "tickets-filter-capsule",
        "tickets-find",
        "tickets-state",
        "tickets-filters",
        "tickets-labels",
        "tickets-milestone",
        "tickets-kind",
        "tickets-repo",
        "tickets-sort",
        "tickets-list",
        "tickets-row-t-55",
        "tickets-row-t-41",
        "tickets-loading",
        "tickets-error",
        "tickets-none",
        "pick-sort-0",
        "new-channel-name",
        "new-channel-scope",
        "new-channel-create",
        "new-channel-error",
    ];
    // The kit's root holds the screen and, over it, any sheet.
    let screen = on_screen(rt)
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
    let all = rt.elements();
    // What a panel covers is hidden: under 1100 points the rail covers the main column, and a
    // dialog, sheet or popover (role "dialog") covers the screen behind it. What is drawn before
    // the panel and inside it is not seen; the pixels at its places are the panel's, which differ
    // with the host's rasteriser and the toolkit's layout. Its words are left out; keys stay.
    let rail_or_dialog = |k: &str| k == "rail" || k.ends_with("-dialog");
    let covers: Vec<(usize, [f32; 4])> = all
        .iter()
        .enumerate()
        .filter(|(_, e)| e.role == "dialog" || e.key.as_deref().is_some_and(rail_or_dialog))
        .map(|(at, e)| {
            let [rx, ry, rw, rh] = e.rect;
            (at, [rx, ry, rx + rw, ry + rh])
        })
        .collect();
    // The bar floats over the page: an element drawn before it and reaching into it has the
    // bar's pixels at that place, the bar's glyphs, which differ with the host's fonts.
    let bar = all
        .iter()
        .position(|e| e.key.as_deref() == Some("home-bar"))
        .map(|at| (at, all[at].rect));
    let list = all
        .iter()
        .position(|e| e.key.as_deref() == Some("system-list"))
        .map(|at| (at, all[at].rect[1]));
    let keep: Vec<bool> = (0..all.len()).map(|i| shown(&all, i)).collect();
    // On the Mac, Settings' card clips its list's rows at the list's foot, above the window's.
    // The phone's drawings stay as kept (D-1016-3).
    let held = all
        .iter()
        .position(|e| e.key.as_deref() == Some("settings-list") && screen[2] != PHONE.0)
        .map(|at| (at, all[at].rect[1] + all[at].rect[3]));
    // System's list, too, ends above the window's foot on the Mac, and clips its rows there.
    let system_foot = all
        .iter()
        .position(|e| e.key.as_deref() == Some("system-list") && screen[2] != PHONE.0)
        .map(|at| (at, all[at].rect[1] + all[at].rect[3]));
    // The Tickets list and a ticket's page scroll inside the window, and clip their rows above its
    // foot on the Mac, where the glyph tips they leave differ with the host's rasteriser (t-943).
    let scroll_foot = all
        .iter()
        .position(|e| {
            matches!(e.key.as_deref(), Some("tickets-list" | "ticket-main")) && screen[2] != PHONE.0
        })
        .map(|at| (at, all[at].rect[1] + all[at].rect[3]));
    for (i, e) in all.into_iter().enumerate().filter(|(i, _)| keep[*i]) {
        let key = e.key.as_deref().filter(|k| KEYS.contains(k) || is_tick(k));
        let text = e.text.as_deref().filter(|t| !t.is_empty());
        if key.is_none() && text.is_none() {
            continue;
        }
        let under_bar = bar.is_some_and(|(at, [bx, by, bw, bh])| {
            let [x, y, w, h] = e.rect;
            i < at && x < bx + bw && x + w > bx && y < by + bh && y + h > by
        });
        if key.is_none()
            && covers.iter().any(|&(at, [x0, y0, x1, y1])| {
                let [x, y, w, h] = e.rect;
                i < at && x >= x0 && y >= y0 && x + w <= x1 && y + h <= y1
            })
        {
            continue;
        }
        // A text that begins above the screen, or above System's list after it, has scrolled up
        // under the header: the pixels there are the header's glyph tips, which differ with the
        // host's rasteriser. A text of System's list is checked on the part below the list's
        // top, and passed over only when nothing of it shows; any other, on or off the screen.
        let end = e.rect[1] + e.rect[3];
        let seen = match list {
            _ if text.is_none() || end <= screen[1] => Some(e.rect),
            Some((at, ly)) if i > at => below(e.rect, ly),
            _ => (e.rect[1] >= screen[1]).then_some(e.rect),
        };
        // A text that reaches past the window's foot is checked on the part inside it. A sliver of
        // under half its height, above the window's foot or the foot of the list that holds it
        // (Settings', System's, Tickets' or a ticket page's, on the Mac), shows only glyph tips, whose inks differ with the host's
        // rasteriser (macOS and Linux sample different ones there): it is marked, with the colour the
        // text is set in, not sampled.
        let foot = screen[1] + screen[3];
        let clip = [held, system_foot, scroll_foot]
            .into_iter()
            .flatten()
            .filter(|&(at, _)| i > at)
            .fold(foot, |clip, (_, end)| end.min(clip));
        // A text below a list's foot but above the window's is cut by the window's foot alone.
        let sliver = text.is_some()
            && seen.is_some_and(|[_, y, _, h]| {
                [clip, foot]
                    .into_iter()
                    .any(|c| y < c && (c - y) < h * 0.5 - 0.5)
            });
        let seen = seen.map(|[x, y, w, h]| {
            if text.is_some() && y + h > foot + 0.5 {
                [x, y, w, (foot - y).max(0.0)]
            } else {
                [x, y, w, h]
            }
        });
        let [x, y, rw, rh] = e.rect.map(f32::round);
        out += &format!(
            "{} {:?} {x} {y} {rw} {rh} {}",
            key.unwrap_or("-"),
            text.unwrap_or(""),
            if under_bar {
                "under the bar".to_owned()
            } else if sliver {
                // The text's own colour stands for the ink the sliver cannot show.
                format!(
                    "cut by the foot ink={}",
                    e.text_color.map_or("none".to_owned(), |c| c.hex())
                )
            } else if let Some(seen) = seen {
                colours(w, h, &rgba, scale, seen)
            } else {
                "cut by the top".to_owned()
            }
        );
        if let Some(label) = &e.label {
            out += &format!(" label={label:?}");
        }
        out.push('\n');
    }
    out
}

/// On the Mac, no text or control of any screen but the full-size image (D-430-1) is under the
/// window's close, minimise and zoom buttons (t-430). Every kept drawing passes through here,
/// so every screen the drawings cover is checked at the widths they are drawn at.
fn clear_of_the_window_buttons(rt: &mut Runtime<State>, name: &str) {
    let phone = on_screen(rt)
        .iter()
        .any(|e| e.key.as_deref() == Some("screen") && e.rect[2] == PHONE.0);
    if phone || read(rt, |st| matches!(st.top(), ui::Screen::Image(_))) {
        return;
    }
    let lights = rune::Chrome::DEFAULT
        .traffic_light_rects()
        .expect("the Mac's buttons");
    for e in on_screen(rt).into_iter().filter(|e| !e.exiting) {
        if !(e.text.is_some() || e.focusable) {
            continue;
        }
        let [x, y, w, h] = e.rect;
        for [lx, ly, lw, lh] in lights {
            assert!(
                !(x < lx + lw && lx < x + w && y < ly + lh && ly < y + h),
                "{name}: {:?} {:?} is under the window's buttons",
                e.key,
                e.rect
            );
        }
    }
}

pub(crate) fn compare(rt: &mut Runtime<State>, name: &str) {
    compare_with(rt, name, crate::shots::dir());
}

/// [`compare`] with the screenshot directory given, which `compare` takes from `SCREENSHOTS`.
pub(crate) fn compare_with(rt: &mut Runtime<State>, name: &str, shots: Option<PathBuf>) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("screens")
        .join(format!("{name}.txt"));
    // Let what fades in finish, so the drawing holds the colours the screen settles on.
    for _ in 0..60 {
        if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
            break;
        }
    }
    clear_of_the_window_buttons(rt, name);
    crate::ui::split::level(rt, name);
    let now = drawing(rt);
    if let Some(dir) = shots {
        crate::shots::write(rt, &dir, name);
    }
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
    if let Some(diff) = first_difference(&kept, &now) {
        panic!(
            "{name} differs from {}; run with UPDATE_SCREENS=1 if the change is meant\n{diff}",
            path.display()
        );
    }
    crate::access_tests::check(rt, name);
}

/// Where `now` first differs from `kept`: the line's number and the two lines, or `None` when
/// they are the same text.
fn first_difference(kept: &str, now: &str) -> Option<String> {
    if kept == now {
        return None;
    }
    let (mut k, mut n) = (kept.lines(), now.lines());
    let mut line = 1;
    loop {
        match (k.next(), n.next()) {
            (Some(a), Some(b)) if a == b => line += 1,
            (None, None) => return Some(format!("line {line}: the two differ in line endings")),
            (a, b) => {
                let show = |l: Option<&str>| l.map_or("(no line)".to_owned(), |l| l.to_owned());
                return Some(format!(
                    "line {line}:\n  kept: {}\n  now:  {}",
                    show(a),
                    show(b)
                ));
            }
        }
    }
}

#[test]
fn a_wait_that_times_out_says_how_long_it_waited_and_where() {
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    let line = line!() + 2;
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        until_within(&mut rt, Duration::from_millis(20), |_| false);
    }));
    let message = *caught.unwrap_err().downcast::<String>().unwrap();
    let rest = message
        .strip_prefix("the read never landed in ")
        .unwrap_or_else(|| panic!("unexpected message: {message}"));
    let (waited, at) = rest.split_once(" (waited at ").unwrap();
    let secs: f64 = waited
        .strip_suffix("ms")
        .map(|ms| ms.parse::<f64>().unwrap() / 1000.0)
        .or_else(|| waited.strip_suffix('s').map(|s| s.parse().unwrap()))
        .unwrap_or_else(|| panic!("no duration in: {message}"));
    assert!(secs >= 0.02, "waited {secs}s, less than the limit");
    assert!(
        at.starts_with(&format!("{}:{line}:", file!())),
        "caller location not named: {message}"
    );
}

#[test]
fn the_tests_measure_with_the_repo_fonts_alone() {
    let rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    assert_eq!(rt.font_families(), ("Inter", "IBM Plex Mono"));
    assert!(!rune::text::system_fonts_enabled());
}

#[test]
fn a_difference_names_its_first_line_only() {
    assert_eq!(first_difference("a\nb\n", "a\nb\n"), None);
    assert_eq!(
        first_difference("a\nb\nc\n", "a\nB\nC\n").as_deref(),
        Some("line 2:\n  kept: b\n  now:  B")
    );
    assert_eq!(
        first_difference("a\n", "a\nb\n").as_deref(),
        Some("line 2:\n  kept: (no line)\n  now:  b")
    );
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
        tap(&mut rt, "connect");
        until(&mut rt, field_settled);
        assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
        assert!(has(&rt, "home"), "{:?}", texts(&rt));
        // Home reads Needs you and the inbox after the field's check; the tickets count is nav's.
        until(&mut rt, |st| st.landed == 2);
        assert!(has(&rt, "home-tickets") && !has(&rt, "owed-2"));
        // The tap on Connect left the mouse over General's first post, whose hover bar would
        // cover the day line above it, a text only its edges show and rasterisers draw alike by
        // no rule.
        rt.pointer_move(-1.0, -1.0);
        rt.frame(1.0 / 60.0);
        compare(&mut rt, name);
    }
    // The Mac then opens General beside the left column, and reads its threads.
    let lists = [
        "nav",
        "needs-you",
        "inbox",
        "system",
        "topics?general=1&state=any&order=started",
    ]
    .map(|r| format!("{KEPT}/api/{r}"));
    assert!(
        fake.asked().iter().all(|url| lists.contains(url)),
        "{:?}",
        fake.asked()
    );
}

#[test]
fn http_is_refused_at_the_field() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, Prefs::memory(), PHONE);
    type_address(&mut rt, "http://yard.example.ts.net");
    tap(&mut rt, "connect");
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
    tap(&mut rt, "connect");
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
        tap(&mut rt, "connect");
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
    assert!(has(&rt, "channel-general"));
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
    tap(&mut rt, "try-again");
    until(&mut rt, home_settled);
    assert!(has(&rt, "channel-general"));
}

#[test]
fn a_changed_origin_that_fails_leaves_the_kept_one() {
    let fake = Arc::new(Fake::silent());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    tap(&mut rt, "change-address");
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).contains(&KEPT.to_owned()),
        "the field holds the kept origin"
    );

    type_address(&mut rt, "other.example.ts.net");
    tap(&mut rt, "connect");
    until(&mut rt, field_settled);
    assert!(
        texts(&rt).contains(&"Could not reach Yard at https://other.example.ts.net".to_owned())
    );
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));

    fake.come_back();
    tap(&mut rt, "connect");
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
    let mut rt = headless(
        ui::app(
            Arc::clone(&gate) as _,
            kept(KEPT),
            device(PHONE, Profile::None),
        ),
        PHONE,
    );
    rt.frame(0.0);
    // The first read is held at the gate; the second is answered at once. Each read runs on its
    // own thread and the gate holds whichever reaches it first, so the second read starts only
    // once the first is at the gate.
    rt.update(|st, _| ui::home::refresh(st));
    let start = Instant::now();
    while gate.reads() == 0 {
        rt.frame(1.0 / 60.0);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the first read never reached the gate"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, |st| st.landed == 1);
    assert!(has(&rt, "channel-general"), "the newer read is shown");
    // Let the older read, which found no answer, land after it.
    gate.let_through();
    until(&mut rt, |st| st.landed == 2);
    // The gated read failed at the nav; the newer one read the nav, Needs you and the inbox.
    assert_eq!(gate.reads(), 4);
    assert!(has(&rt, "channel-general"), "{:?}", texts(&rt));
    assert!(!has(&rt, "home-error"));
}

#[test]
fn an_answer_to_a_read_made_before_the_field_opened_changes_nothing() {
    let gate = Arc::new(GatedFirst::new());
    let mut rt = headless(
        ui::app(
            Arc::clone(&gate) as _,
            kept(KEPT),
            device(PHONE, Profile::None),
        ),
        PHONE,
    );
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
    tap(&mut rt, "connect");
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
    tap(&mut rt, "connect");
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
    until(&mut rt, home_and_beside_settled(size.0));
    rt
}

/// Home, read from the fixtures, at the bottom of the stack.
pub(crate) fn home_ready(size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), size);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_and_beside_settled(size.0));
    rt
}

fn version_line() -> String {
    "Version 7.8.9".to_owned()
}

fn commit_line() -> String {
    "Commit abc123def456".to_owned()
}

/// Settings, opened from home's gear, with its reads landed.
pub(crate) fn settings_open(rt: &mut Runtime<State>) {
    tap(rt, "home-settings");
    rt.frame(1.0 / 60.0);
    until(
        rt,
        |st| matches!(st.top(), ui::Screen::Settings(s) if s.read.is_some()),
    );
}

/// Opens About from the app's version at the foot of Settings.
fn about_from_settings(rt: &mut Runtime<State>) {
    settings_open(rt);
    tap(rt, "settings-version");
    rt.frame(1.0 / 60.0);
}

#[test]
fn about_opens_from_the_version_at_the_foot_of_settings_and_not_from_home() {
    let mut rt = home_with(Profile::Ends(NOW + 200 * DAY), PHONE);
    assert!(
        !texts(&rt).contains(&"About".to_owned()),
        "no About row on Home"
    );
    about_from_settings(&mut rt);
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
    about_from_settings(&mut rt);
    assert!(texts(&rt).contains(&version_line()));
    assert!(!has(&rt, "about-profile"));
}

#[test]
fn a_profile_that_cannot_be_read_says_so_and_home_does_not_warn() {
    let mut rt = home_with(Profile::Unreadable, PHONE);
    assert!(!has(&rt, "profile-warning"));
    about_from_settings(&mut rt);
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
    tap(&mut rt, "profile-warning");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Profile ends on 3 Dec 2026".to_owned()));
}

static CLOCK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(NOW);

#[test]
fn an_open_home_follows_the_clock_when_it_is_drawn_again() {
    let fake = Arc::new(Fake::console());
    let device = Device {
        info: Info::unbundled(),
        now: || CLOCK.load(std::sync::atomic::Ordering::SeqCst),
        ..device(PHONE, Profile::Ends(NOW + 15 * DAY))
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

pub(crate) fn shown_stub(rt: &mut Runtime<State>) -> Option<String> {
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
    tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "home") && !has(&rt, "stub"));
    assert!(has(&rt, "channel-general"), "Home keeps its read");
    assert_eq!(read(&mut rt, State::depth), 1);
}

#[test]
fn two_stubs_deep_back_goes_one_step_at_a_time() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "A channel");
    open_stub(&mut rt, "A thread");
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A thread"));
    assert_eq!(read(&mut rt, State::depth), 3);
    tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A channel"));
    assert!(has(&rt, "back"), "Home is under it");
    tap(&mut rt, "back");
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

/// A console that owes `n` threads, ids 1 to `n`, and serves the fixtures for the rest.
struct Owing(usize);

impl Fetch for Owing {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if url.ends_with("/api/nav") {
            // `n` owed and nothing else: no recorded answer waits either.
            let mut answer = Fake::console().get(url)?;
            let mut nav: serde_json::Value = serde_json::from_str(&answer.body).unwrap();
            nav["pending_answers"] = 0.into();
            answer.body = nav.to_string();
            return Ok(answer);
        }
        if !url.ends_with("/api/needs-you") {
            return Fake::console().get(url);
        }
        let mut body: serde_json::Value =
            serde_json::from_str(crate::fixtures::needs_you::NEEDS_YOU).unwrap();
        let first = body["topics"][0].clone();
        body["topics"] = (1..=self.0)
            .map(|i| {
                let mut t = first.clone();
                t["id"] = i.into();
                t["title"] = format!("Owed thread {i}").into();
                t
            })
            .collect();
        Ok(Answer {
            status: 200,
            body: body.to_string(),
        })
    }
}

pub(crate) fn home_owing(n: usize, size: (f32, f32)) -> Runtime<State> {
    let mut rt = headless(
        ui::app(
            Arc::new(Owing(n)) as _,
            kept(KEPT),
            device(size, Profile::None),
        ),
        size,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

/// Opens Needs you over a settled Home: the Mac's Inbox row, or straight in under 900 points,
/// where Home draws no Needs you; then waits for its list.
pub(crate) fn inbox(rt: &mut Runtime<State>) {
    if has(rt, "needs-you") {
        tap(rt, "needs-you");
    } else {
        rt.update(|st, _| ui::home::open_needs(st));
    }
    until(rt, |st| matches!(st.top(), ui::Screen::Needs(_)));
    rt.frame(1.0 / 60.0);
}

pub(crate) const WIDE: (f32, f32) = (1200.0, 800.0);

#[test]
fn home_draws_channels_direct_and_the_yard_list_at_390_and_1200() {
    let mut rt = home_ready(PHONE);
    for key in [
        "home-title",
        "home-health",
        "home-settings",
        "channel-general",
        "role-surveyor",
        "home-tickets",
        "home-system",
        "home-reports",
    ] {
        assert!(has(&rt, key), "{key}");
    }
    assert!(has(&rt, "home-bar") && !has(&rt, "main"));
    // No Needs you card and no trouble sentence: Inbox is the bar's.
    assert!(!has(&rt, "needs-you") && !has(&rt, "owed-2"));
    assert!(
        !texts(&rt).iter().any(|t| t.contains("daily budget")),
        "{:?}",
        texts(&rt)
    );
    compare(&mut rt, "home-phone");

    let mut rt = home_ready(WIDE);
    assert!(has(&rt, "main") && !has(&rt, "home-bar") && !has(&rt, "rail"));
    for key in [
        "needs-you",
        "side-search",
        "home-tickets",
        "home-system",
        "home-reports",
        "side-settings",
    ] {
        assert!(has(&rt, key), "{key}");
    }
    assert!(
        !has(&rt, "home-settings"),
        "the Mac's gear is at the column's foot"
    );
    compare(&mut rt, "home-1200");
}

#[test]
fn width_decides_the_layout_at_899_and_900() {
    let mut rt = home_ready((899.0, 800.0));
    assert!(has(&rt, "home-bar") && !has(&rt, "main"));
    compare(&mut rt, "home-899");
    let mut rt = home_ready((900.0, 800.0));
    // The header counts threads once the channel is read: draw it only then, or it sits 6 lower.
    (0..2000).any(|_| {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(Duration::from_millis(5));
        has(&rt, "channel-counts")
    });
    assert!(has(&rt, "main") && !has(&rt, "home-bar"));
    compare(&mut rt, "home-900");
}

#[test]
fn a_mark_is_drawn_for_each_role() {
    let rt = home_ready(PHONE);
    for role in [
        "surveyor",
        "flywheel",
        "switchyard",
        "coordinator",
        "design",
    ] {
        assert!(has(&rt, &format!("mark-{role}")), "{role}");
    }
    // No role in the fixture has a session running.
    assert!(!has(&rt, "running-surveyor"));
}

#[test]
fn a_row_opens_its_channel_role_page_or_thread() {
    let mut rt = home_ready(PHONE);
    // Home's "+" opens a menu of places, not a screen: `new_thread.rs` tests it.
    for (key, name) in [
        ("channel-general", "General"),
        ("channel-eval", "eval"),
        ("role-surveyor", "Surveyor"),
    ] {
        tap(&mut rt, key);
        rt.frame(1.0 / 60.0);
        let shown = read(&mut rt, |st| match st.top() {
            Screen::Channel(c) => c.place.title(),
            _ => String::new(),
        });
        assert!(shown.eq_ignore_ascii_case(name), "{key} opened {shown}");
        assert_eq!(read(&mut rt, State::depth), 2);
        tap(&mut rt, "back");
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "home"));
    }
    // An owed row, in Needs you.
    inbox(&mut rt);
    tap(&mut rt, "owed-2");
    rt.frame(1.0 / 60.0);
    let thread = read(&mut rt, |st| match st.top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    });
    assert_eq!(thread, Some(2));
}

#[test]
fn needs_you_lists_every_owed_thread_and_a_row_opens_it() {
    // Home draws no Needs you card (console-api.md, The phone, under 900px): the list is the
    // Needs you screen's, with every owed thread.
    let mut rt = home_owing(7, PHONE);
    assert!(!has(&rt, "owed-1"));
    inbox(&mut rt);
    assert!(has(&rt, "needs") && !has(&rt, "home"));
    assert!(has(&rt, "owed-1") && has(&rt, "owed-7"));
    tap(&mut rt, "owed-7");
    rt.frame(1.0 / 60.0);
    let opened = read(&mut rt, |st| match st.top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    });
    assert_eq!(opened, Some(7), "owed-7 opens thread 7");
    assert_eq!(read(&mut rt, State::depth), 3);

    // On the Mac the Inbox row opens the same list in the main column, over General.
    let mut rt = home_owing(7, WIDE);
    until(&mut rt, |st| st.depth() > 1);
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs"));
    tap(&mut rt, "needs-you");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs") && has(&rt, "owed-7"));
}

#[test]
fn nothing_owed_reads_nothing_needs_you() {
    let mut rt = home_owing(0, PHONE);
    inbox(&mut rt);
    assert!(texts(&rt).contains(&"Nothing needs you".to_owned()));
}

/// The rectangle of the element keyed `key`.
pub(crate) fn rect(rt: &Runtime<State>, key: &str) -> [f32; 4] {
    element(rt, key).unwrap_or_else(|| panic!("no {key}")).rect
}

#[test]
fn the_mac_keeps_the_list_beside_the_thread() {
    let mut rt = home_ready(WIDE);
    inbox(&mut rt);
    tap(&mut rt, "owed-1");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, ThreadRead::Ready(_))),
    );
    // An owed thread goes to its home, the channel, with the thread beside it (D-1004-1).
    for _ in 0..600 {
        if !has(&rt, "needs") {
            break;
        }
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "rail") && has(&rt, "home") && !has(&rt, "needs"));
    assert_eq!(rect(&rt, "side-card")[2], 560.0);
    compare(&mut rt, "home-1200-rail");

    // Another place picked on the left closes the thread (app.md, On the Mac).
    tap(&mut rt, "channel-general");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "rail") && has(&rt, "home") && !has(&rt, "needs"));
    assert!(texts(&rt).contains(&"General".to_owned()));
    // Needs you kept no thread: the owed one went to its channel.
    tap(&mut rt, "needs-you");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "rail") && has(&rt, "needs"));
}

/// The colours rendered at each text drawn inside its span of points across, one text each, as
/// the kept drawings write them: `bg=#… ink=#…`.
fn inks(rt: &mut Runtime<State>, texts: &[(&str, (f32, f32))]) -> Vec<String> {
    let screen = rect(rt, "kit-root");
    let (w, h, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let all = on_screen(rt);
    texts
        .iter()
        .map(|&(text, (x0, x1))| {
            let found: Vec<_> = all
                .iter()
                .filter(|e| !e.exiting && e.text.as_deref() == Some(text))
                .filter(|e| e.rect[0] >= x0 && e.rect[0] + e.rect[2] <= x1)
                .collect();
            assert_eq!(found.len(), 1, "one {text:?} between {x0} and {x1}");
            colours(w, h, &rgba, w as f32 / screen[2], found[0].rect)
        })
        .collect()
}

/// The thread on top has had its read land and the owner's newest post told to the console as
/// seen, and the answer to that tell applied: `fake` recorded the `seen` write with the newest
/// post, and nothing is out for the thread (D-299-5).
fn seen_told(fake: &Fake, st: &State) -> bool {
    let Screen::Thread(t) = st.top() else {
        return false;
    };
    let ThreadRead::Ready(thread) = &t.read else {
        return false;
    };
    let newest = thread.posts.last().map(|p| p.id);
    let tail = format!("/api/topics/{}/seen", t.id);
    let told = fake.written().into_iter().any(|(_, url, body)| {
        url.ends_with(&tail)
            && serde_json::from_slice::<serde_json::Value>(&body).unwrap()["post"].as_u64()
                == newest
    });
    told && t.idle()
}

#[test]
fn under_1100_the_rail_covers_the_main_column() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), (1000.0, 800.0));
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    // The tell's answer is held, to show the wait does not end before it.
    fake.hold_writes();
    inbox(&mut rt);
    tap(&mut rt, "owed-1");
    let told = |fake: &Fake| {
        fake.written()
            .iter()
            .any(|(_, url, _)| url.ends_with("/seen"))
    };
    let start = Instant::now();
    while !told(&fake) {
        rt.frame(1.0 / 60.0);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the tell never went"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(Duration::from_millis(5));
        assert!(
            !read(&mut rt, |st| seen_told(&fake, st)),
            "the wait ends while the tell's answer is out"
        );
    }
    fake.release_writes();
    // The drawing is taken once the open's two requests are over: the thread's read, and the
    // tell of the post it has seen, its write recorded by the console and its answer applied.
    until(&mut rt, |st| seen_told(&fake, st));
    let [x, _, w, _] = rect(&rt, "rail");
    let main = rect(&rt, "main");
    assert_eq!((x, w), (main[0], main[2]));
    assert!(has(&rt, "home"), "the left column stays");
    compare(&mut rt, "home-1000-rail");
    // The drawing leaves out the words under the rail, so the settled ink is checked on text it
    // keeps: a channel row of the left column, still unread, and two lines of the thread's card
    // in the rail. The thread opens at its newest end, so its first option is above the view.
    let left = (0.0, x);
    let rail = (x, x + w);
    assert_eq!(
        inks(
            &mut rt,
            &[
                ("General", left),
                ("Create each repo when its task first runs", rail),
                ("Create the first 5 now and the rest later", rail)
            ]
        ),
        [
            "bg=#e0e0e0 ink=#202020",
            "bg=#e0e0e0 ink=#202020",
            "bg=#e0e0e0 ink=#202020",
        ]
    );
}

#[test]
fn a_replayed_edge_swipe_pops_one_screen() {
    let mut rt = home_ready(PHONE);
    open_stub(&mut rt, "A channel");
    open_stub(&mut rt, "A thread");
    // From the left edge across half the width, as Rune's own swipe test.
    rt.touch(1, rune::TouchPhase::Started, 5.0, 320.0, 0.0);
    rt.touch(1, rune::TouchPhase::Moved, 105.0, 320.0, 0.4);
    rt.frame(0.4);
    rt.touch(1, rune::TouchPhase::Moved, 205.0, 320.0, 0.8);
    rt.frame(0.4);
    rt.touch(1, rune::TouchPhase::Ended, 205.0, 320.0, 1.0);
    rt.frame(0.2);
    assert_eq!(shown_stub(&mut rt).as_deref(), Some("A channel"));
    assert_eq!(read(&mut rt, State::depth), 2);
}

#[test]
fn the_lists_are_read_again_every_ten_seconds() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    let before = fake.asked().len();
    assert_eq!(before, 3);
    rt.frame(5.0);
    assert_eq!(fake.asked().len(), before, "not before ten seconds");
    rt.frame(5.5);
    until(&mut rt, |st| st.landed == 2);
    assert_eq!(fake.asked().len(), before + 3);
}

#[test]
fn a_pull_past_the_top_reads_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    let before = fake.asked().len();
    pull_down(&mut rt);
    until(&mut rt, |st| st.landed == 2);
    assert_eq!(fake.asked().len(), before + 3, "one pull reads once");
}

/// A finger dragged down 360 points from near the top of the window, then lifted.
fn pull_down(rt: &mut Runtime<State>) {
    let t = 1.0;
    rt.touch(1, rune::TouchPhase::Started, 200.0, 200.0, t);
    for i in 1..=12 {
        rt.touch(
            1,
            rune::TouchPhase::Moved,
            200.0,
            200.0 + 30.0 * i as f32,
            t + 0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, rune::TouchPhase::Ended, 200.0, 560.0, t + 0.3);
}

/// Home with nothing owed and no channel or role listed, so its rows fit the phone.
fn nearly_empty(path: &str, body: &mut serde_json::Value) {
    if path.ends_with("/api/nav") {
        body["works"] = serde_json::json!([]);
        body["direct"] = serde_json::json!([]);
    }
    if path.ends_with("/api/needs-you") {
        body["alerts"] = serde_json::json!([]);
        body["topics"] = serde_json::json!([]);
    }
}

#[test]
fn a_list_shorter_than_its_view_can_be_pulled_to_read_again() {
    let mut rt = home_over(&Console::new(nearly_empty), PHONE);
    let before = read(&mut rt, |st| st.landed);
    let max = rt
        .scroll_max_f64("home-list")
        .expect("Home's list scrolls")
        .1;
    assert_eq!(max, 0.0, "the rows fit, with no extra point to pan");
    pull_down(&mut rt);
    // Frames a tenth of a millisecond apart, so the ten-second clock cannot be what reads.
    let start = Instant::now();
    while read(&mut rt, |st| st.landed) == before {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the pull read again"
        );
        rt.frame(1e-4);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A console that serves the fixtures, each edited by `edit(path, body)` first, and answers 500
/// to the paths in `failing`.
pub(crate) struct Console {
    edit: fn(&str, &mut serde_json::Value),
    failing: Mutex<Vec<&'static str>>,
}

impl Console {
    pub(crate) fn new(edit: fn(&str, &mut serde_json::Value)) -> Arc<Console> {
        Arc::new(Console {
            edit,
            failing: Mutex::default(),
        })
    }

    pub(crate) fn fail(&self, paths: &[&'static str]) {
        *self.failing.lock().unwrap() = paths.to_vec();
    }
}

impl Fetch for Console {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if self
            .failing
            .lock()
            .unwrap()
            .iter()
            .any(|p| url.ends_with(p))
        {
            return Ok(Answer {
                status: 500,
                body: String::new(),
            });
        }
        let mut answer = Fake::console().get(url)?;
        if let Ok(mut body) = serde_json::from_str(&answer.body) {
            (self.edit)(url, &mut body);
            answer.body = body.to_string();
        }
        Ok(answer)
    }
}

pub(crate) fn unedited(_: &str, _: &mut serde_json::Value) {}

/// Home over `fetch`, read once.
fn home_over(fetch: &Arc<Console>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = headless(
        ui::app(
            Arc::clone(fetch) as _,
            kept(KEPT),
            device(size, Profile::None),
        ),
        size,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    // The Mac opens General once Home's read lands; wait for General's own read too.
    until(&mut rt, home_and_beside_settled(size.0));
    rt
}

/// Reads Home again and waits for its answer to land.
fn reread(rt: &mut Runtime<State>) {
    rt.update(|st, _| ui::home::refresh(st));
    until(rt, |st| !ui::home::reading(st));
}

#[test]
fn a_failed_needs_you_read_is_not_an_empty_inbox() {
    // Home under 900 points draws no Needs you; the Mac's Inbox row reads again instead of
    // opening an empty list.
    let console = Console::new(unedited);
    console.fail(&["/api/needs-you"]);
    let mut rt = home_over(&console, WIDE);
    tap(&mut rt, "needs-you");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs-list"), "no list was read to open");
    assert!(!texts(&rt).contains(&"Nothing needs you".to_owned()));
    // Trying again, with the console back, reads it.
    console.fail(&[]);
    tap(&mut rt, "needs-you");
    until(&mut rt, |st| !ui::home::reading(st));
    tap(&mut rt, "needs-you");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "owed-2"), "{:?}", texts(&rt));
}

#[test]
fn a_needs_you_read_that_fails_later_keeps_the_last_list() {
    let console = Console::new(unedited);
    let mut rt = home_over(&console, WIDE);
    console.fail(&["/api/needs-you"]);
    reread(&mut rt);
    tap(&mut rt, "needs-you");
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "owed-2") && !has(&rt, "needs-error"));
    assert!(!texts(&rt).contains(&"Nothing needs you".to_owned()));
    // The nav is read all the same: it is the read that must answer.
    let mut rt = home_over(&console, WIDE);
    tap(&mut rt, "needs-you");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "needs-list"), "never read, so nothing opens");
    console.fail(&[]);
    reread(&mut rt);
    console.fail(&["/api/needs-you"]);
    reread(&mut rt);
    tap(&mut rt, "needs-you");
    rt.frame(1.0 / 60.0);
    assert!(
        has(&rt, "owed-2"),
        "the Needs you list is the last one read"
    );
}

/// The open count Home's Tickets row shows, if any, with Home drawn.
fn open_count(rt: &mut Runtime<State>) -> Option<u32> {
    read(rt, |st| match st.top() {
        Screen::Home(h) => match &h.read {
            Read::Ready(lists) => lists.tickets,
            _ => None,
        },
        _ => None,
    })
}

/// While set, the nav [`nav_counts_or_not`] edits gives no `open_tickets`, as an older `yardd`.
static NO_COUNT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn nav_counts_or_not(url: &str, body: &mut serde_json::Value) {
    if url.ends_with("/api/nav") && NO_COUNT.load(std::sync::atomic::Ordering::SeqCst) {
        body.as_object_mut().unwrap().remove("open_tickets");
    }
}

#[test]
fn the_tickets_row_counts_open_tickets_from_the_nav_and_keeps_the_last_count() {
    use std::sync::atomic::Ordering::SeqCst;
    let open = crate::client::nav::get(&*Arc::new(Fake::console()), KEPT)
        .unwrap()
        .open_tickets
        .unwrap();
    assert!(open > 0);
    let console = Console::new(nav_counts_or_not);
    NO_COUNT.store(true, SeqCst);
    let mut rt = home_over(&console, PHONE);
    assert_eq!(open_count(&mut rt), None);
    assert!(has(&rt, "home-tickets"), "the row is drawn with no count");
    NO_COUNT.store(false, SeqCst);
    reread(&mut rt);
    assert_eq!(open_count(&mut rt), Some(open));
    assert!(texts(&rt).contains(&open.to_string()), "{:?}", texts(&rt));
    NO_COUNT.store(true, SeqCst);
    reread(&mut rt);
    assert_eq!(open_count(&mut rt), Some(open));
}

#[test]
fn homes_poll_requests_no_ticket_list() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, |st| !ui::home::reading(st));
    // Two more timed reads.
    for _ in 0..2 {
        rt.frame(ui::home::EVERY + 0.1);
        until(&mut rt, |st| !ui::home::reading(st));
    }
    let navs = fake
        .asked()
        .iter()
        .filter(|u| u.ends_with("/api/nav"))
        .count();
    assert!(navs >= 3, "{:?}", fake.asked());
    assert!(
        !fake.asked().iter().any(|u| u.ends_with("/api/tickets")),
        "{:?}",
        fake.asked()
    );
    assert_eq!(open_count(&mut rt), Some(11));
}

fn nav_owes_eleven(url: &str, body: &mut serde_json::Value) {
    if url.ends_with("/api/nav") {
        body["needs_you"] = 11.into();
    }
}

#[test]
fn the_inbox_count_is_the_navs_needs_you_not_the_topic_rows() {
    // Needs you lists fewer topics than `nav.needs_you`, which also counts what else is owed.
    let console = Console::new(nav_owes_eleven);
    let rt = home_over(&console, WIDE);
    let t = texts(&rt);
    assert!(t.contains(&"11".to_owned()), "{t:?}");
}

fn on_the_address_screen_rt() -> Runtime<State> {
    runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE)
}

#[test]
fn the_deadline_moves_on_with_no_home_to_read() {
    let mut rt = on_the_address_screen_rt();
    assert!(has(&rt, "field"));
    rt.frame(1.0 / 60.0);
    let first = read(&mut rt, State::due).expect("a deadline is set");
    rt.frame(first + 1.0);
    let moved = read(&mut rt, State::due).expect("a deadline is set");
    assert!(
        moved > first + 1.0,
        "{first} then {moved}: still in the past"
    );
    // The next frame does not take the same step again.
    rt.frame(1.0 / 60.0);
    assert_eq!(read(&mut rt, State::due), Some(moved));
}

/// A console whose first read waits at a gate, then answers from the fixtures like the rest.
struct SlowFirst {
    reads: AtomicUsize,
    open: Mutex<bool>,
    opened: Condvar,
}

impl SlowFirst {
    fn let_through(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

impl Fetch for SlowFirst {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if self.reads.fetch_add(1, Ordering::SeqCst) == 0 {
            let open = self.open.lock().unwrap();
            let (_open, timeout) = self
                .opened
                .wait_timeout_while(open, Duration::from_secs(10), |open| !*open)
                .unwrap();
            assert!(!timeout.timed_out(), "the gate was never opened");
        }
        Fake::console().get(url)
    }
}

#[test]
fn a_read_that_has_not_landed_is_not_superseded_by_the_schedule() {
    let slow = Arc::new(SlowFirst {
        reads: AtomicUsize::new(0),
        open: Mutex::new(false),
        opened: Condvar::new(),
    });
    let mut rt = headless(
        ui::app(
            Arc::clone(&slow) as _,
            kept(KEPT),
            device(PHONE, Profile::None),
        ),
        PHONE,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    while slow.reads.load(Ordering::SeqCst) == 0 {
        std::thread::sleep(Duration::from_millis(5));
    }
    // Ten seconds pass with the first read still out.
    rt.frame(10.5);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        slow.reads.load(Ordering::SeqCst),
        1,
        "no second batch while the first is out"
    );
    slow.let_through();
    until(&mut rt, home_settled);
    assert!(
        has(&rt, "channel-general"),
        "the first read's answer is drawn"
    );
    assert_eq!(
        slow.reads.load(Ordering::SeqCst),
        3,
        "one batch of three reads"
    );
}

/// The nav with `activity` set on two roles.
fn active(path: &str, body: &mut serde_json::Value) {
    if path.ends_with("/api/nav") {
        body["direct"][0]["activity"] = "working".into();
        body["direct"][1]["activity"] = "has_it".into();
    }
}

/// The opacities of the spinner's dots on screen, `d0` to `d24`.
/// The pixels of the one spinner on screen, a working role's, rendered now; `None` when none.
fn spinner(rt: &mut Runtime<State>) -> Option<Vec<u8>> {
    let all = on_screen(rt);
    let n = all.iter().filter(|e| e.role == "progressbar").count();
    assert!(n <= 1, "one spinner");
    let at = |k: &String| k.starts_with("working-");
    let key = all.into_iter().find_map(|e| e.key.filter(at))?;
    let shot = rt.capture_subtree_pixels(&key).expect("renders");
    (n == 1).then(|| shot.to_rgba().expect("has pixels").2)
}

#[test]
fn an_active_role_draws_an_indicator_and_no_words() {
    let mut rt = home_over(&Console::new(active), PHONE);
    assert!(has(&rt, "working-surveyor") && has(&rt, "has-it-flywheel"));
    assert!(!has(&rt, "working-flywheel") && !has(&rt, "has-it-surveyor"));
    assert!(
        texts(&rt)
            .iter()
            .all(|t| !t.contains("working") && !t.contains("has_it") && !t.contains("has it")),
        "{:?}",
        texts(&rt)
    );
    // It moves for the role that is working.
    rt.frame(0.1);
    let before = spinner(&mut rt).expect("a spinner");
    rt.frame(0.35);
    assert_ne!(spinner(&mut rt), Some(before), "the spinner moves");
    // The name the row gives to a reader says the state.
    let labels: Vec<String> = on_screen(&rt).into_iter().filter_map(|e| e.label).collect();
    assert!(
        labels.contains(&"Surveyor is working".to_owned()),
        "{labels:?}"
    );
    assert!(labels.contains(&"Flywheel has it".to_owned()), "{labels:?}");
    // A role that only holds the post has a still mark and no spinner.
    fn holding(path: &str, body: &mut serde_json::Value) {
        if path.ends_with("/api/nav") {
            body["direct"][1]["activity"] = "has_it".into();
        }
    }
    let mut rt = home_over(&Console::new(holding), PHONE);
    assert!(has(&rt, "has-it-flywheel") && spinner(&mut rt).is_none());
    rt.frame(0.35);
    assert!(spinner(&mut rt).is_none());
}

#[test]
fn roles_with_no_direct_thread_come_last() {
    let rt = home_ready(PHONE);
    let mut keys: Vec<(f32, String)> = on_screen(&rt)
        .into_iter()
        .filter_map(|e| Some((e.rect[1], e.key?.strip_prefix("role-")?.to_owned())))
        .collect();
    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
    let order: Vec<&str> = keys.iter().map(|(_, k)| k.as_str()).collect();
    // The fixture's one Direct thread is with the coordinator.
    assert_eq!(
        order,
        [
            "coordinator",
            "surveyor",
            "flywheel",
            "switchyard",
            "design"
        ]
    );
}

/// The needs-you fixture with its three rows placed: a piece of work, a stream and General; and
/// the nav with a hidden piece of work.
fn placed_and_hidden(path: &str, body: &mut serde_json::Value) {
    if path.ends_with("/api/needs-you") {
        body["topics"][0]["work"] = "eval".into();
        body["topics"][1]["work"] = "flaky-tests".into();
        body["topics"][2]["work"] = serde_json::Value::Null;
    }
    if path.ends_with("/api/nav") {
        let mut hidden = body["works"][0].clone();
        hidden["slug"] = "secret".into();
        hidden["name"] = "Secret".into();
        hidden["hidden"] = true.into();
        hidden["last_at"] = 1_796_300_000_000_i64.into();
        body["works"].as_array_mut().unwrap().push(hidden);
    }
}

/// A park the owner takes sits first in Needs you, with no thread.
fn with_an_owner_park(path: &str, body: &mut serde_json::Value) {
    if path.ends_with("/api/needs-you") {
        body["topics"].as_array_mut().unwrap().insert(
            0,
            serde_json::json!({"kind": "park", "ticket": "t-49", "title": "A parked ticket",
                "reason": "ci_failed", "since": 1_796_300_000_000_i64}),
        );
    }
}

#[test]
fn a_park_the_owner_takes_is_a_row_and_does_not_hide_the_other_owed_threads() {
    let mut rt = home_over(&Console::new(with_an_owner_park), PHONE);
    inbox(&mut rt);
    let shown = texts(&rt);
    assert!(has(&rt, "owed-park-t-49"), "{shown:?}");
    assert!(
        shown.contains(&"t-49 parked: ci_failed".to_owned()),
        "{shown:?}"
    );
    // The threads read beside it still list.
    assert!(has(&rt, "owed-2"), "{shown:?}");
}

#[test]
fn an_owed_row_names_its_channel_and_a_hidden_one_is_not_listed() {
    let mut rt = home_over(&Console::new(placed_and_hidden), PHONE);
    assert!(has(&rt, "channel-eval") && has(&rt, "channel-flaky-tests"));
    assert!(
        !has(&rt, "channel-secret"),
        "a hidden channel is not listed"
    );
    inbox(&mut rt);
    let shown = texts(&rt);
    for row in [
        "Switchyard in Eval",
        "Surveyor in Flaky tests",
        "Flywheel in General",
    ] {
        assert!(shown.contains(&row.to_owned()), "{row}: {shown:?}");
    }
    assert!(!shown.contains(&"Secret".to_owned()));
    let rt = home_over(&Console::new(placed_and_hidden), WIDE);
    assert!(has(&rt, "channel-eval") && !has(&rt, "channel-secret"));
}

#[test]
fn mac_home_title_sits_below_the_window_controls_at_600_and_1200() {
    for size in [(600.0, 800.0), WIDE] {
        let mut rt = home_ready(size);
        rt.set_chrome_insets(rune::ChromeInsets::default().with_top(28.0));
        rt.frame(0.0);
        let [_, y, _, _] = rect(&rt, "home-title");
        assert!(
            y >= 28.0,
            "home-title top {y} is under the controls at {size:?}"
        );
    }
}

#[test]
fn a_text_under_the_header_is_checked_on_what_shows_of_it() {
    // Only the part below the top is sampled; a text wholly above it has none.
    assert_eq!(
        below([4.0, 46.0, 30.0, 20.0], 48.0),
        Some([4.0, 48.0, 30.0, 18.0])
    );
    assert_eq!(
        below([4.0, 50.0, 30.0, 20.0], 48.0),
        Some([4.0, 50.0, 30.0, 20.0])
    );
    assert_eq!(below([4.0, 20.0, 30.0, 20.0], 48.0), None);
    // A 20x20 white screen with a black stroke at row 6, at scale 1, under a text whose
    // box is rows 0 to 10 and whose top is row 4.
    let paint = |rows: std::ops::Range<usize>| {
        let mut rgba = vec![255u8; 20 * 20 * 4];
        for row in rows {
            for px in 0..20 {
                let i = (row * 20 + px) * 4;
                rgba[i..i + 3].fill(0);
            }
        }
        rgba
    };
    let box_ = [0.0, 0.0, 20.0, 10.0];
    let seen = |rgba: &[u8]| colours(20, 20, rgba, 1.0, below(box_, 4.0).unwrap());
    // Ink that shows is in the line; the same ink above the top, under the header, is not, and
    // ink that disappears from what shows changes the line.
    assert_eq!(seen(&paint(6..7)), "bg=#e0e0e0 ink=#000000");
    assert_eq!(seen(&paint(0..4)), "bg=#e0e0e0 ink=#e0e0e0");
    assert_ne!(seen(&paint(6..7)), seen(&paint(0..4)));
}

#[test]
fn t788_inbox_tab_is_not_the_stub() {
    let mut rt = home_ready(PHONE);
    tap(&mut rt, "bar-inbox");
    rt.frame(1.0 / 60.0);
    assert!(
        shown_stub(&mut rt).is_none(),
        "the Inbox tab opens the 'Not built yet' stub"
    );
}

/// A drawing's colours count runs of one colour (t-949); they name the same two colours a count
/// of each pixel did, ties included: the most common, and the furthest from it, each the last in
/// colour order among equals.
#[test]
fn colours_counted_by_runs_match_a_count_of_each_pixel() {
    let each = |w: u32, rgba: &[u8], [x0, y0, x1, y1]: [u32; 4]| {
        let mut seen: std::collections::BTreeMap<[u8; 3], u32> = Default::default();
        for py in y0..y1 {
            for px in x0..x1 {
                let i = ((py * w + px) * 4) as usize;
                *seen.entry([rgba[i], rgba[i + 1], rgba[i + 2]]).or_default() += 1;
            }
        }
        let (&bg, _) = seen.iter().max_by_key(|(_, n)| **n).unwrap();
        let apart =
            |c: &[u8; 3]| -> i32 { (0..3).map(|i| (c[i] as i32 - bg[i] as i32).abs()).sum() };
        let ink = seen.keys().max_by_key(|c| apart(c)).copied().unwrap();
        let hex = |c: [u8; 3]| {
            let [r, g, b] = c.map(|v| (v as u32 + 0x10).min(0xff) & !0x1f);
            format!("#{r:02x}{g:02x}{b:02x}")
        };
        format!("bg={} ink={}", hex(bg), hex(ink))
    };
    let (w, h) = (24u32, 16u32);
    // Stripes, a block and scattered pixels, so rows hold runs of several lengths, and two
    // colours tie for most common, and two for furthest.
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let c: [u8; 3] = match (x, y) {
                (x, _) if x < 12 => [0x20, 0x40, 0x60],
                (_, y) if y < 8 => [0xc0, 0xa0, 0x80],
                (x, y) if (x + y) % 5 == 0 => [0xff, 0xff, 0xff],
                (x, y) if (x * y) % 7 == 0 => [0x00, 0x00, 0x00],
                _ => [0x80, 0x80, 0x80],
            };
            rgba[i..i + 3].copy_from_slice(&c);
            rgba[i + 3] = 0xff;
        }
    }
    for rect in [
        [0, 0, w, h],
        [0, 0, 12, 8],
        [6, 2, 18, 14],
        [11, 7, 13, 9],
        [12, 8, w, h],
        [3, 5, 4, 6],
    ] {
        let [x0, y0, x1, y1] = rect;
        let points = [x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32];
        assert_eq!(
            colours(w, h, &rgba, 1.0, points),
            each(w, &rgba, rect),
            "{rect:?}"
        );
    }
    // A rect wholly past the right or foot holds no pixels.
    assert_eq!(colours(w, h, &rgba, 1.0, [30.0, 0.0, 4.0, 4.0]), "empty");
    assert_eq!(colours(w, h, &rgba, 1.0, [0.0, 20.0, 4.0, 4.0]), "empty");
}

#[test]
fn mac_left_column_has_yard_rows_and_phone_home_has_direct() {
    let fake = Arc::new(Fake::console());
    for size in [MAC, PHONE] {
        let mut rt = runtime(&fake, Prefs::memory(), size);
        type_address(&mut rt, "yard.example.ts.net");
        tap(&mut rt, "connect");
        until(&mut rt, field_settled);
        until(&mut rt, |st| st.landed == 2);
        let t = texts(&rt);
        assert!(
            t.iter().any(|s| s == "Direct"),
            "no Direct at {size:?}: {t:?}"
        );
        assert!(
            t.iter().any(|s| s == "Tickets"),
            "no Tickets at {size:?}: {t:?}"
        );
        assert!(
            t.iter().any(|s| s == "Reports"),
            "no Reports at {size:?}: {t:?}"
        );
        assert!(!t.iter().any(|s| s == "Roles"), "Roles at {size:?}: {t:?}");
    }
}

/// A console that answers from the fixtures, except the channel's page of threads, which waits
/// at a gate until it is let through.
struct HeldChannel {
    asked: AtomicUsize,
    open: Mutex<bool>,
    opened: Condvar,
}

impl Fetch for HeldChannel {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if url.contains("/api/topics?") {
            self.asked.fetch_add(1, Ordering::SeqCst);
            let open = self.open.lock().unwrap();
            let (_open, timeout) = self
                .opened
                .wait_timeout_while(open, Duration::from_secs(10), |open| !*open)
                .unwrap();
            assert!(!timeout.timed_out(), "the gate was never opened");
        }
        Fake::console().get(url)
    }
}

#[test]
fn t1040_home_ready_waits_for_the_beside_channel() {
    let held = Arc::new(HeldChannel {
        asked: AtomicUsize::new(0),
        open: Mutex::new(false),
        opened: Condvar::new(),
    });
    let mut rt = headless(
        ui::app(
            Arc::clone(&held) as _,
            kept(KEPT),
            device(WIDE, Profile::None),
        ),
        WIDE,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    // Home is read and General is open beside it, its read held at the gate.
    let start = Instant::now();
    while !(held.asked.load(Ordering::SeqCst) > 0 && read(&mut rt, home_settled)) {
        rt.frame(1.0 / 60.0);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "General never asked"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    rt.frame(1.0 / 60.0);
    assert!(
        !read(&mut rt, home_and_beside_settled(WIDE.0)),
        "settled while General's read is held"
    );
    assert!(!has(&rt, "channel-counts"));
    *held.open.lock().unwrap() = true;
    held.opened.notify_all();
    until(&mut rt, home_and_beside_settled(WIDE.0));
    assert!(
        has(&rt, "channel-counts"),
        "General's counts line is drawn once it is read"
    );
}
