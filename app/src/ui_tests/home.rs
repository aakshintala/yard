//! Home, its layout and the Needs you flow.

use crate::client::{Answer, Fetch, NoAnswer};
use crate::fixtures::Fake;
use crate::profile::Profile;
use crate::ui::thread::Read as ThreadRead;
use crate::ui::{self, Screen, State};
use crate::ui_tests::*;
use rune::Runtime;
use rune::prefs::Prefs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[test]
fn ipad_new_channel_is_visible_without_hover() {
    for size in [(834.0, 1194.0), (900.0, 1194.0)] {
        let mut ipad = device(size, Profile::None);
        ipad.phone = true;
        let mut rt = runtime_with(&Arc::new(Fake::console()), kept(KEPT), ipad, size);
        rt.update(|st, _| ui::home::refresh(st));
        until(&mut rt, home_and_beside_settled(size.0));
        let button = element(&rt, "channels-new").expect("new channel button exists");
        assert!(
            (button.opacity * button.layer_opacity - 1.0).abs() < 0.001,
            "iPad at width {}: new channel opacity {} (layer {})",
            size.0,
            button.opacity,
            button.layer_opacity
        );
    }
}

#[test]
fn mac_new_channel_is_hidden_until_hover_at_every_wide_width() {
    // The Mac is not a phone: its "+" shows on hover or focus only, so at rest it is transparent
    // at 900 and at 1100 points (the pointer is nowhere over Home in the headless runtime).
    for size in [(900.0, 720.0), (1100.0, 720.0)] {
        let mut rt = runtime(&Arc::new(Fake::console()), kept(KEPT), size);
        rt.update(|st, _| ui::home::refresh(st));
        until(&mut rt, home_and_beside_settled(size.0));
        let button = element(&rt, "channels-new").expect("new channel button exists");
        assert!(
            (button.opacity * button.layer_opacity).abs() < 0.001,
            "Mac at width {}: new channel opacity {} (layer {}) at rest",
            size.0,
            button.opacity,
            button.layer_opacity
        );
    }
}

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
    ] {
        assert!(has(&rt, key), "{key}");
    }
    assert!(has(&rt, "home-bar") && !has(&rt, "main"));
    // No Needs you card and no trouble sentence: Inbox is the bar's.
    assert!(!has(&rt, "needs-you") && !has(&rt, "unread-2"));
    assert!(
        !texts(&rt).iter().any(|t| t.contains("daily budget")),
        "{:?}",
        texts(&rt)
    );
    compare(&mut rt, "home-phone");

    let mut rt = home_ready(WIDE);
    assert!(has(&rt, "main") && !has(&rt, "home-bar") && !has(&rt, "rail"));
    for key in [
        "recent",
        "side-search",
        "home-tickets",
        "home-system",
        "side-settings",
    ] {
        assert!(has(&rt, key), "{key}");
    }
    compare(&mut rt, "home-1200");
    crate::ui::icons::assert_glyph(&rt, "side-settings", "Settings");
    crate::ui::icons::assert_glyph(&rt, "side-glance", "System at a glance");
    assert!(
        !texts(&rt).iter().any(|text| text.contains("Settings")),
        "the left column draws no Settings text: {:?}",
        texts(&rt)
    );
    let column = rect(&rt, "home");
    assert!(
        !on_screen(&rt).iter().any(|element| {
            (element.rect[3] - 1.0).abs() < 0.01
                && element.rect[2] > column[2] * 0.8
                && element.rect[1] + element.rect[3] >= column[1] + column[3] - 48.0
        }),
        "the left column has no one-point divider at its foot"
    );
    let gear = element(&rt, "side-settings").unwrap();
    let icon = on_screen(&rt).into_iter().find(|element| {
        element.role == "icon"
            && element.rect[2] > 0.0
            && element.rect[0] >= gear.rect[0]
            && element.rect[0] + element.rect[2] <= gear.rect[0] + gear.rect[2]
            && element.rect[1] >= gear.rect[1]
            && element.rect[1] + element.rect[3] <= gear.rect[1] + gear.rect[3]
    });
    assert!(icon.is_some_and(|icon| (icon.rect[0] - 16.0).abs() < 0.1));
    tap(&mut rt, "side-settings");
    assert!(
        read(&mut rt, |state| matches!(state.top(), Screen::Settings(_))),
        "tapping the Settings gear opens Settings"
    );

    let mut rt = home_ready(WIDE);
    for _ in 0..100 {
        if element(&rt, "side-settings").is_some_and(|button| button.focused) {
            break;
        }
        press(&mut rt, rune::Key::Tab);
    }
    assert!(
        element(&rt, "side-settings").is_some_and(|button| button.focused),
        "the Settings gear is keyboard-focusable"
    );
    press(&mut rt, rune::Key::Text(" ".into()));
    assert!(
        read(&mut rt, |state| matches!(state.top(), Screen::Settings(_))),
        "pressing the focused gear opens Settings"
    );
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
    tap(&mut rt, "unread-2");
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
    assert!(!has(&rt, "unread-1"));
    inbox(&mut rt);
    assert!(has(&rt, "recent-page") && !has(&rt, "home"));
    assert!(has(&rt, "unread-1") && has(&rt, "unread-7"));
    tap(&mut rt, "unread-7");
    rt.frame(1.0 / 60.0);
    let opened = read(&mut rt, |st| match st.top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    });
    assert_eq!(opened, Some(7), "owed-7 opens thread 7");
    assert_eq!(read(&mut rt, State::depth), 3);

    // On the Mac Recent opens the same list in the main column, over General.
    let mut rt = home_owing(7, WIDE);
    until(&mut rt, |st| st.depth() > 1);
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "recent-page"));
    crate::ui_tests::inbox(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "recent-page") && has(&rt, "unread-7"));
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
    tap(&mut rt, "unread-1");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, ThreadRead::Ready(_))),
    );
    // Needs you's thread row opens as Recent's rows do: the thread beside the list.
    assert!(has(&rt, "rail") && has(&rt, "home") && has(&rt, "recent-needs-list"));
    assert_eq!(rect(&rt, "side-card")[2], 560.0);
    compare(&mut rt, "home-1200-rail");

    // Another place picked on the left closes the thread (app.md, On the Mac).
    tap(&mut rt, "channel-general");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "rail") && has(&rt, "home") && !has(&rt, "recent-needs-list"));
    assert!(texts(&rt).contains(&"General".to_owned()));
    // Recent comes back with the thread it had beside it.
    rt.update(|st, _| crate::ui::recent::open_needs(st));
    rt.frame(1.0 / 60.0);
    assert!(
        has(&rt, "rail") && has(&rt, "recent-needs-list"),
        "{:?}",
        texts(&rt)
    );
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
    tap(&mut rt, "unread-1");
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

/// The nav with a role in each state and one not run as jobs.
fn states(path: &str, body: &mut serde_json::Value) {
    if !path.ends_with("/api/nav") {
        return;
    }
    for row in body["direct"].as_array_mut().expect("direct rows") {
        row["state"] = match row["role"].as_str() {
            Some("surveyor") => "working".into(),
            Some("flywheel") => "idle".into(),
            Some("switchyard" | "coordinator") => "stuck".into(),
            _ => serde_json::Value::Null,
        };
    }
}

#[test]
fn a_role_s_state_is_a_dot_on_its_mark_and_in_its_label() {
    for (size, on) in [(PHONE, "phone"), (WIDE, "mac")] {
        for (dark, shade) in [(false, "light"), (true, "dark")] {
            let mut rt = home_over(&Console::new(states), size);
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            for key in [
                "working-surveyor",
                "idle-flywheel",
                "stuck-switchyard",
                "stuck-coordinator",
            ] {
                assert!(has(&rt, key), "{on} {shade}: no {key}");
            }
            assert!(
                ["working-design", "idle-design", "stuck-design"]
                    .iter()
                    .all(|k| !has(&rt, k)),
                "a role not run as jobs has no dot"
            );
            // The dot sits past the mark's lower right corner.
            let [mx, my, mw, mh] = rect(&rt, "mark-surveyor");
            let [x, y, w, h] = rect(&rt, "working-surveyor");
            assert!(x + w > mx + mw && y + h > my + mh && x > mx && y > my);
            let labels: Vec<String> = on_screen(&rt).into_iter().filter_map(|e| e.label).collect();
            for label in [
                "Surveyor, working",
                "Flywheel, idle",
                "Switchyard, stuck",
                "Coordinator, stuck, 1 unread",
                "Design",
            ] {
                assert!(labels.contains(&label.to_owned()), "{label}: {labels:?}");
            }
            // No spinner, and no words for a state on the screen.
            assert!(on_screen(&rt).iter().all(|e| e.role != "progressbar"));
            assert!(
                texts(&rt)
                    .iter()
                    .all(|t| !["working", "idle", "stuck"].contains(&t.as_str())),
                "{:?}",
                texts(&rt)
            );
            compare(&mut rt, &format!("home-states-{on}-{shade}"));
        }
    }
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
        body["topics"][0]["place"] = "#eval".into();
        body["topics"][1]["work"] = "flaky-tests".into();
        body["topics"][1]["place"] = "#flaky-tests".into();
        body["topics"][2]["work"] = serde_json::Value::Null;
        body["topics"][2]["place"] = "General".into();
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
    assert!(has(&rt, "unread-2"), "{shown:?}");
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
    for row in ["in #eval", "in #flaky-tests", "in General"] {
        assert!(shown.contains(&row.to_owned()), "{row}: {shown:?}");
    }
    assert!(!shown.contains(&"Secret".to_owned()));
    let rt = home_over(&Console::new(placed_and_hidden), WIDE);
    assert!(has(&rt, "channel-eval") && !has(&rt, "channel-secret"));
}

#[test]
fn an_owed_direct_thread_with_no_channel_reads_direct() {
    // A role's question outside any channel, not in its standing topic: yardd places it with
    // the role's name (D-1485-1).
    fn direct(path: &str, body: &mut serde_json::Value) {
        if path.ends_with("/api/needs-you") {
            body["topics"][2]["work"] = serde_json::Value::Null;
            body["topics"][2]["direct_role"] = serde_json::Value::Null;
            body["topics"][2]["place"] = "flywheel".into();
        }
        // The Inbox's read holds the thread, and names who wrote its newest post.
        if path.ends_with("/api/inbox") {
            body["needs"] = serde_json::json!([{
                "id": 215,
                "title": "t-38 parked twice",
                "place": "flywheel",
                "last": "t-38 parked twice",
                "last_from": "flywheel",
            }]);
        }
    }
    let mut rt = home_over(&Console::new(direct), PHONE);
    inbox(&mut rt);
    let shown = texts(&rt);
    for part in ["Flywheel", "Direct"] {
        assert!(shown.contains(&part.to_owned()), "{part}: {shown:?}");
    }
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
fn a_sliver_of_a_text_under_the_header_is_told_from_one_mostly_showing() {
    let text = [4.0, 182.0, 30.0, 12.0];
    // 2 of its 12 points show, then 8, then none.
    assert!(sliver_below(text, 192.0));
    assert!(!sliver_below(text, 186.0));
    assert!(!sliver_below(text, 194.0));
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
            !t.iter().any(|s| s == "Reports"),
            "a Reports row at {size:?}: {t:?}"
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
