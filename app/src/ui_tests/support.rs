//! The helpers several screens' tests share: the devices and runtimes they draw on, the waits,
//! the readers of what a screen shows, and the drawing kept in `screens/` with its comparison.
//! Every screen's tests reach them through `crate::ui_tests`.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::prefs::Prefs;
use rune::{App, Env, Key, KeyEvent, Mods, Runtime};

use crate::bundle::Info;
use crate::fixtures::Fake;
use crate::flags::Flags;
use crate::profile::Profile;
use crate::ui::thread::tick::is_tick;
use crate::ui::{self, Device, Screen, State};
use crate::ui_tests::{element, on_screen, shown, tap};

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
        system_panel: false,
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
        picking: None,
        boxed: Default::default(),
        // Drawn at the device's own size: the Mac's 115% is drawn by `text_size`'s tests and by
        // the access check (`access_tests::check`).
        text_size: 100,
        theme: rune::ColorScheme::System,
        card: None,
        reduced_motion: false,
    }
}

/// The monospace face the tests measure code with, kept in the repo for tests only
/// (`tests/fonts/`, with its licence). The app's own code face is the system's monospace.
const TEST_MONO: &[u8] = include_bytes!("../../tests/fonts/IBMPlexMono-Regular.ttf");

/// `app` with no window, measuring text with nothing taken from the host: no system font is
/// loaded (not for the monospace slot, nor as a fallback for a glyph Inter lacks), the sans slot
/// is Rune's bundled Inter and the mono slot [`TEST_MONO`], and the scale and languages are
/// fixed. Every test's runtime is made here, so the switch is off before any text is laid out.
pub(crate) fn headless(app: App<State>, size: (f32, f32)) -> Runtime<State> {
    rune::text::set_system_fonts(false);
    set_fonts(app.headless_runtime(size, Env::new(false, 2.0)))
}

/// [`headless`] as a launch runs it: the app's `on_ready` runs too, after the first frame.
pub(crate) fn launched(app: App<State>, size: (f32, f32)) -> Runtime<State> {
    rune::text::set_system_fonts(false);
    let mut rt = set_fonts(app.headless_runtime_with_on_ready(size, Env::new(false, 2.0)));
    rt.frame(0.0);
    rt.frame(1.0 / 60.0);
    rt
}

fn set_fonts(mut rt: Runtime<State>) -> Runtime<State> {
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

pub(crate) fn runtime_with(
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
    ui::home::settled(st)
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

/// The height two rectangles share, or none when they do not meet.
fn overlap(a: [f32; 4], b: [f32; 4]) -> Option<f32> {
    let [ax, ay, aw, ah] = a;
    let [bx, by, bw, bh] = b;
    let h = (ay + ah).min(by + bh) - ay.max(by);
    (ax < bx + bw && bx < ax + aw && h > 0.0).then_some(h)
}

/// The part of `rect` at or below `top`, or none when it is all above: a text scrolled up under
/// the header is checked on what shows of it, and is passed over only when nothing does.
pub(crate) fn below(rect: [f32; 4], top: f32) -> Option<[f32; 4]> {
    let [x, y, w, h] = rect;
    let cut = (top - y).max(0.0);
    (cut < h).then_some([x, y + cut, w, h - cut])
}

/// Whether what shows of `rect` below `top` is a sliver: something, but under half its height.
pub(crate) fn sliver_below(rect: [f32; 4], top: f32) -> bool {
    below(rect, top).is_some_and(|[_, _, _, h]| h < rect[3] * 0.5 - 0.5)
}

/// The drawing of a screen and any sheet over it: each keyed element of the app and each text,
/// with where it sits and the colours rendered there, in tree order.
pub(crate) fn drawing(rt: &mut Runtime<State>) -> String {
    /// How far under the picker's foot, in points, its shadow still shades a text's background.
    const SHADOW: f32 = 16.0;
    const KEYS: &[&str] = &[
        "ticket-pick-input",
        "ticket-pick-save",
        "ticket-pick-cancel",
        "ticket-pick-line",
        "ticket-pick-option-urgent",
        "ticket-pick-option-normal",
        "ticket-pick-option-low",
        "ticket-pick-option-none",
        "ticket-pick-option-First",
        "ticket-pick-option-Second",
        "ticket-pick-label-old",
        "ticket-pick-label-other",
        "ticket-change-priority",
        "ticket-change-milestone",
        "ticket-change-labels",
        "ticket-edit-title",
        "ticket-edit-body",
        "ticket-edit-running",
        "ticket-edit-stale",
        "ticket-edit-see-new",
        "ticket-edit-save",
        "ticket-edit-cancel",
        "ticket-edit-line",
        "reply-model",
        "compose-model",
        "model-auto",
        "model-haiku",
        "model-sonnet",
        "model-opus",
        "effort-auto",
        "effort-low",
        "effort-medium",
        "effort-high",
        "updating",
        "text-file",
        "quote-702",
        "sheet-id",
        "file-bar",
        "file-name",
        "file-browser",
        "file-body",
        "file-text",
        "file-retry",
        "file-801",
        "file-802",
        "file-803",
        "file-804",
        "file-805",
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
        "image-share",
        "stub-name",
        "home-title",
        "home-health",
        "home-settings",
        "home-glance",
        "home-list",
        "home-bar",
        "bar-home",
        "bar-home-dot",
        "bar-recent-icon",
        "bar-recent-count",
        "bar-recent",
        "recent",
        "recent-page",
        "recent-title",
        "recent-list",
        "recent-older",
        "recent-retry",
        "bar-tickets",
        "home-new",
        "home-tickets",
        "home-system",
        "new-channel",
        "new-channel-name",
        "new-channel-scope",
        "new-channel-open",
        "channel-save",
        "new-channel-line",
        "needs-more",
        "needs",
        "main",
        "rail",
        "ticket-handle",
        "side-settings",
        "side-glance",
        "glance-panel",
        "panel-word",
        "panel-loading",
        "panel-failed",
        "panel-retry",
        "panel-attention",
        "panel-fuel",
        "panel-machines",
        "panel-full",
        "settings",
        "settings-picture",
        "settings-list",
        "settings-foot",
        "settings-version",
        "settings-yardd",
        "settings-origin",
        "settings-address",
        "settings-text-size",
        "text-size-smaller",
        "text-size-value",
        "text-size-larger",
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
        // The roles of `ui/mark/retired_tests.rs`, so the colours of their pictures and mark
        // are drawn.
        "picture-archivist",
        "picture-builder",
        "mark-scribe",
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
        "thread-close",
        "thread-details",
        "rail-panel",
        "rail-body",
        "thread-top",
        "thread-about",
        "about-500",
        "thread-continues",
        "thread-continued-in",
        "thread-posts",
        "thread-loading",
        "thread-error",
        "thread-try-again",
        "reply",
        "editing",
        "editing-cancel",
        "edit-problem",
        "edit-current",
        "edit-current-text",
        "edited-12",
        "history-list",
        "version-0",
        "version-1",
        "version-2",
        "send",
        "send-error",
        "new-messages",
        "channel",
        "channel-list",
        "channel-counts",
        "channel-about",
        "sheet-close",
        "compose",
        "compose-text",
        "compose-send",
        "compose-panel",
        "compose-line",
        "phone-shell",
        "attach-plus",
        "new-replies",
        "new-92",
        "bar-search",
        "side-search",
        "search",
        "search-capsule",
        "search-field",
        "chip-kind",
        "chip-in",
        "chip-from",
        "search-list",
        "search-named-head",
        "named-channel-flaky-tests",
        "named-role-flywheel",
        "search-named-rule",
        "search-loading",
        "search-empty",
        "search-more",
        "result-30",
        "result-50",
        "result-t-56",
        "find-bar",
        "find-count",
        "system",
        "system-list",
        "system-head",
        "system-tab-bar",
        "system-tabs",
        "system-tab-overview",
        "system-tab-work",
        "system-tab-machines",
        "system-tab-fuel",
        "system-tab-reports",
        "system-panel",
        "system-glance",
        "glance-work",
        "glance-machines",
        "glance-fuel",
        "system-version",
        "rounds-fold",
        "rounds-loading",
        "rounds-try-again",
        "confirm-D-131-1",
        "confirm-D-131-1-yes",
        "confirm-D-131-1-no",
        "confirm-D-132-1",
        "confirm-D-132-1-yes",
        "confirm-D-132-1-no",
        "confirm-state-D-118-2",
        "question-18",
        "question-34",
        "pick-18-A",
        "pick-18-B",
        "pick-18-done",
        "pick-18-failed",
        "pick-18-without",
        "recommended-18",
        "note-18",
        "form-18",
        "owner-card-60",
        "continue-60",
        "hand-60",
        "dismiss-60",
        "owner-line-60",
        "needs-select",
        "needs-done",
        "recent-mark-all-read",
        "recent-filters",
        "recent-filter-all",
        "recent-filter-unread",
        "recent-filter-needs",
        "recent-unread-list",
        "recent-needs-list",
        "recent-unread-50",
        "recent-needs-you-215",
        "all-read",
        "unread-50",
        "unread-latest-13",
        "unread-latest-14",
        "owed-about-1",
        "owed-about-215",
        "unread-about-50",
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
        "ticket-tabs",
        "ticket-tab-overview",
        "ticket-tab-activity",
        "ticket-tab-decisions",
        "ticket-tab-runs",
        "ticket-main",
        "ticket-facts",
        "ticket-comments",
        "ticket-comments-heading",
        "ticket-comments-earlier",
        "ticket-comment",
        "ticket-comment-send",
        "ticket-comment-error",
        "thread-working",
        "ticket-builder",
        "session",
        "session-totals",
        "session-facts",
        "session-ticket",
        "session-events",
        "session-notice",
        "session-pruned",
        "session-sign-in",
        "command-1",
        "command-2",
        "command-3",
        "group-1",
        "group-8",
        "command-6",
        "search-sign-in",
        "reports-list",
        "reports-repos",
        "reports-repo-all",
        "reports-repo-example/fiber",
        "reports-repo-example/yard",
        "reports-example-yard",
        "reports-example-fiber",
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
        "tickets-repo-all",
        "tickets-repo-example/fiber",
        "tickets-repo-example/yard",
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
    let shades: Vec<(usize, [f32; 4])> = all
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            matches!(
                e.key.as_deref(),
                Some("forward-picker-dialog" | "shelf-put-dialog")
            )
        })
        .map(|(at, e)| (at, e.rect))
        .collect();
    // The model menu floats over the thread or the box. What it covers whole is its own pixels,
    // and what it covers in part, or shades, is its edge and shadow, which differ with the host's
    // rasteriser.
    let model_menu = all
        .iter()
        .position(|e| {
            matches!(
                e.key.as_deref(),
                Some("reply-model-menu-menu" | "compose-model-menu-menu")
            )
        })
        .map(|at| (at, all[at].rect));
    // The bar floats over the page: an element drawn before it and reaching into it has the
    // bar's pixels at that place, the bar's glyphs, which differ with the host's fonts.
    let bar = all
        .iter()
        .position(|e| e.key.as_deref() == Some("home-bar"))
        .map(|at| (at, all[at].rect));
    // A post menu can overlap the wide working line. Sample the uncovered left part, not
    // the menu's text, when the line itself starts to the left of the menu.
    let post_menu = all
        .iter()
        .position(|e| e.key.as_deref() == Some("post-menu-menu"))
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
    for (i, e) in all.iter().enumerate().filter(|(i, _)| keep[*i]) {
        let key = e
            .key
            .as_deref()
            .filter(|k| KEYS.contains(k) || is_tick(k) || is_state_dot(k));
        let text = e.text.as_deref().filter(|t| !t.is_empty());
        if key.is_none() && text.is_none() {
            continue;
        }
        // A channel-list descendant wholly above its viewport is hidden by the header. Sampling
        // there picks up the header's glyph tips, which differ between rasterisers.
        let mut parent = e.parent;
        let mut under_header = false;
        while let Some(at) = parent {
            let ancestor = &all[at];
            if ancestor.key.as_deref() == Some("channel-list") {
                let bottom = e.rect[1] + e.rect[3];
                under_header = bottom > screen[1] && bottom <= ancestor.rect[1];
                break;
            }
            parent = ancestor.parent;
        }
        let under_bar = bar.is_some_and(|(at, [bx, by, bw, bh])| {
            let [x, y, w, h] = e.rect;
            i < at && x < bx + bw && x + w > bx && y < by + bh && y + h > by
        });
        let [x, y, bw, bh] = e.rect;
        let in_menu = model_menu.is_some_and(|(at, [mx, my, mw, mh])| {
            i < at && x >= mx && y >= my && x + bw <= mx + mw && y + bh <= my + mh
        });
        if key.is_none()
            && (in_menu
                || covers.iter().any(|&(at, [x0, y0, x1, y1])| {
                    i < at && x >= x0 && y >= y0 && x + bw <= x1 && y + bh <= y1
                }))
        {
            continue;
        }
        // Texts and controls, not the panes behind the menu, which are mostly clear of it.
        let under_menu = (text.is_some() || bh <= 44.0)
            && model_menu.is_some_and(|(at, [mx, my, mw, mh])| {
                let near = [
                    mx - SHADOW,
                    my - SHADOW,
                    mw + 2.0 * SHADOW,
                    mh + 2.0 * SHADOW,
                ];
                i < at && overlap(e.rect, near).is_some()
            });
        // The destination picker's shadow falls under its foot. The pixels of a text there are a
        // gradient, whose most common shade differs with the host's rasteriser.
        let under_shadow = text.is_some()
            && shades.iter().any(|&(at, [x0, y0, w0, h0])| {
                let [x, y, w, h] = e.rect;
                let foot = y0 + h0;
                i < at && x < x0 + w0 && x + w > x0 && y < foot + SHADOW && y + h > foot
            });
        // A text the picker covers only part of is sampled from the picker's pixels. Where all
        // the picker's texts in it are under a quarter of their height, those pixels are glyph tips,
        // which differ with the host's rasteriser (t-1566).
        let picker_tips = text.is_some()
            && shades.iter().any(|&(at, picker)| {
                let held: Vec<bool> = all[at + 1..]
                    .iter()
                    .filter(|t| t.text.as_deref().is_some_and(|s| !s.is_empty()))
                    .filter_map(|t| overlap(e.rect, t.rect).map(|h| h < t.rect[3] * 0.25))
                    .collect();
                i < at
                    && overlap(e.rect, picker).is_some()
                    && !held.is_empty()
                    && held.iter().all(|&tip| tip)
            });
        // A text that begins above the screen, or above System's list after it, has scrolled up
        // under the header: the pixels there are the header's glyph tips, which differ with the
        // host's rasteriser. A text of System's list is checked on the part below the list's
        // top, and passed over when nothing of it shows; where under half its height shows, those
        // are glyph tips too, so it is marked, as at a list's foot below. Any other text is
        // passed over when it begins above the screen.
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
        let top_sliver =
            text.is_some() && list.is_some_and(|(at, ly)| i > at && sliver_below(e.rect, ly));
        let seen = seen.map(|[x, y, mut w, h]| {
            if key == Some("thread-working")
                && let Some((at, [mx, my, _, mh])) = post_menu
                && i < at
                && x < mx
                && x + w > mx
                && y < my + mh
                && y + h > my
            {
                w = mx - x;
            }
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
            if under_header {
                "under the header".to_owned()
            } else if under_bar {
                "under the bar".to_owned()
            } else if top_sliver || sliver || under_shadow || picker_tips || under_menu {
                // The text's own colour stands for the ink that is not sampled.
                format!(
                    "{} ink={}",
                    if top_sliver {
                        "cut by the top"
                    } else if sliver {
                        "cut by the foot"
                    } else if under_shadow {
                        "under the shadow"
                    } else if under_menu {
                        "under the menu"
                    } else {
                        "under the picker"
                    },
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
        let [x, y, w, h] = e.visible;
        if w <= 0.0 || h <= 0.0 {
            continue;
        }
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
    // Let what fades in finish, so the drawing holds the colours the screen settles on.
    for _ in 0..60 {
        if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
            break;
        }
    }
    clear_of_the_window_buttons(rt, name);
    crate::ui::split::level(rt, name);
    let now = drawing(rt);
    if cfg!(target_os = "linux") {
        assert!(
            !now.contains(['⌘', '⌥', '⌃']),
            "{name}: Mac shortcut glyph on a Ctrl screen"
        );
        for e in on_screen(rt) {
            if let Some(help) = e.help.as_deref() {
                assert!(
                    !help.contains(['⌘', '⌥', '⌃']),
                    "{name}: Mac shortcut glyph in help for {:?}: {help}",
                    e.key
                );
            }
        }
    }
    // A desktop shortcut is drawn differently off the Mac. Keep both drawings so Mac's
    // unchanged labels and geometry remain checked as well as Linux's.
    let platform_name =
        if cfg!(target_os = "linux") && now.contains("Ctrl+") && !name.ends_with("-linux") {
            format!("{name}-linux")
        } else {
            name.to_owned()
        };
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("screens")
        .join(format!("{platform_name}.txt"));
    if let Some(dir) = shots {
        crate::shots::write(rt, &dir, &platform_name);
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

/// Whether a screen reader is told that the control named `name` is the selected one.
pub(crate) fn selected(rt: &Runtime<State>, name: &str) -> bool {
    let tree = rt.accessibility_tree();
    tree.nodes
        .iter()
        .any(|(_, n)| n.label() == Some(name) && n.is_selected() == Some(true))
}

/// The dot of a role's state on its mark or picture under Direct, `<state>-<role>`.
fn is_state_dot(key: &str) -> bool {
    ["working-", "idle-", "stuck-"]
        .iter()
        .any(|state| key.starts_with(state))
}

/// Where `now` first differs from `kept`: the line's number and the two lines, or `None` when
/// they are the same text.
pub(crate) fn first_difference(kept: &str, now: &str) -> Option<String> {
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

/// The space from post `id`'s row top to its own writer's name: the padding above its header.
/// The name is the nearest one at or below the row's top.
pub(crate) fn header_space(rt: &Runtime<State>, name: &str, id: u64) -> f32 {
    let row = crate::ui_tests::rect(rt, &format!("post-{id}"));
    let name_top = crate::ui_tests::on_screen(rt)
        .into_iter()
        .filter(|e| !e.exiting && e.text.as_deref() == Some(name) && e.rect[1] >= row[1] - 0.5)
        .map(|e| e.rect[1])
        .fold(f32::MAX, f32::min);
    name_top - row[1]
}
