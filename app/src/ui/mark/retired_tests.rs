//! A retired role's name, picture and mark in the app (console-api.md, Pictures, "Drawn").

use std::io::Cursor;
use std::sync::Arc;

use image::{ImageFormat, Rgba, RgbaImage};
use rune::{ColorScheme, Key, Runtime};
use serde_json::{Value, json};

use crate::client::nav::Nav;
use crate::fixtures::Fake;
use crate::ui::State;
use crate::ui::compose::Names;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{
    MAC, PHONE, WIDE, compare, has, home_settled, on_screen, press, rect, runtime, tap, texts,
    until,
};

/// The roles of thread 10 as these tests name them, so that their keys are their own in the
/// drawings: `archivist`, retired, with a picture and a name; `scribe`, retired, with its mark
/// alone; and `builder`, configured, with a picture and a name.
const RENAMED: [(&str, &str); 3] = [
    ("\"design\"", "\"archivist\""),
    ("\"switchyard\"", "\"scribe\""),
    ("\"flywheel\"", "\"builder\""),
];

fn solid(rgb: [u8; 3]) -> Vec<u8> {
    let [r, g, b] = rgb;
    let mut out = Cursor::new(Vec::new());
    RgbaImage::from_pixel(64, 64, Rgba([r, g, b, 255]))
        .write_to(&mut out, ImageFormat::Png)
        .unwrap();
    out.into_inner()
}

/// The fixtures with those three roles in thread 10 and in the nav. `short` cuts the thread to
/// the root and one short message from each of the three, so that they are on screen together.
fn fake(short: bool) -> Arc<Fake> {
    let fake = Fake::console();
    let (red, blue) = (solid([200, 30, 30]), solid([30, 60, 200]));
    let (red_at, blue_at) = (
        crate::pictures::sha256_hex(&red),
        crate::pictures::sha256_hex(&blue),
    );
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    let gone = ["design", "switchyard", "flywheel"];
    nav["direct"]
        .as_array_mut()
        .unwrap()
        .retain(|row| !gone.iter().any(|g| row["role"] == *g));
    let roles = nav["roles"].as_object_mut().unwrap();
    roles.retain(|id, _| !gone.contains(&id.as_str()));
    roles.insert(
        "builder".into(),
        json!({"name": "Mason", "picture": blue_at,
               "mark": {"glyph": "crown", "colour": "rose"}}),
    );
    nav["retired"] = json!({
        "archivist": {"name": "Lantern", "picture": red_at,
                      "mark": {"glyph": "pill", "colour": "teal"}},
        "scribe": {"name": null, "picture": null,
                   "mark": {"glyph": "key", "colour": "green"}},
    });
    fake.serve("/api/nav", nav.to_string());
    let mut thread = crate::fixtures::thread::serve("/api/topics/10")
        .unwrap()
        .to_owned();
    for (from, to) in RENAMED {
        thread = thread.replace(from, to);
    }
    let mut thread: Value = serde_json::from_str(&thread).unwrap();
    thread["subscribers"] = json!([
        "owner",
        "archivist",
        "builder",
        "surveyor",
        "scribe",
        "coordinator"
    ]);
    if short {
        let posts = thread["posts"].as_array_mut().unwrap();
        posts.retain(|p| [10, 12, 15, 16].iter().any(|id| p["id"] == *id));
        for post in &mut posts[1..] {
            post["text"] = json!("Fine by me.");
            post["files"] = json!([]);
            post["reply_to"] = Value::Null;
        }
        thread["question"] = Value::Null;
    }
    fake.serve("/api/topics/10", thread.to_string());
    fake.picture("archivist", &red_at, &red);
    fake.picture("builder", &blue_at, &blue);
    Arc::new(fake)
}

fn thread(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = opened(fake, size, 10);
    until(&mut rt, |st| st.tried >= 2);
    rt.frame(1.0 / 60.0);
    rt
}

/// For each element shown under `key` inside `within`, how far apart the channels of its most
/// coloured pixel are, out of 255. The middle half is read, which a round picture fills.
fn colour_of(rt: &mut Runtime<State>, key: &str, within: [f32; 4]) -> Vec<u8> {
    let screen = rect(rt, "kit-root");
    let (w, h, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = w as f32 / screen[2];
    let [wx, wy, ww, wh] = within;
    on_screen(rt)
        .into_iter()
        .filter(|e| !e.exiting && e.key.as_deref() == Some(key))
        .map(|e| e.rect)
        // A message scrolled out of the window has no pixels to read.
        .filter(|[x, y, ew, eh]| *x >= wx && *y >= wy && x + ew <= wx + ww && y + eh <= wy + wh)
        .map(|[x, y, ew, eh]| {
            let span = |from: f32, size: f32, end: u32| {
                let at = |v: f32| ((v * scale) as u32).min(end);
                at(from + size / 4.0)..at(from + size * 3.0 / 4.0)
            };
            let mut most = 0;
            for py in span(y, eh, h) {
                for px in span(x, ew, w) {
                    let at = ((py * w + px) * 4) as usize;
                    let px = &rgba[at..at + 3];
                    let apart = px.iter().max().unwrap() - px.iter().min().unwrap();
                    most = most.max(apart);
                }
            }
            most
        })
        .collect()
}

/// Every one of `key` shown `within` is drawn, without colour when `grayed` and in it when not.
#[track_caller]
fn drawn(rt: &mut Runtime<State>, key: &str, within: [f32; 4], grayed: bool) {
    let found = colour_of(rt, key, within);
    assert!(!found.is_empty(), "{key} is shown in {within:?}");
    let right = found.iter().all(|c| match grayed {
        true => *c <= 24,
        false => *c > 60,
    });
    assert!(right, "{key} grayed={grayed}: {found:?}");
}

#[test]
fn a_retired_role_is_grayed_in_a_thread_and_a_configured_one_is_not() {
    for theme in [ColorScheme::Light, ColorScheme::Dark] {
        // Tall enough that a message from each role is in sight past the question's card.
        let mut rt = thread(&fake(false), (WIDE.0, 1200.0));
        rt.update(move |st, _| st.theme = theme);
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).iter().any(|t| t == "Lantern"), "its name");
        let window = rect(&rt, "kit-root");
        let bar = rect(&rt, "thread-subscribers");
        // The bar's picture, and one beside a message.
        drawn(&mut rt, "picture-archivist", window, true);
        assert!(colour_of(&mut rt, "picture-archivist", window).len() > 1);
        drawn(&mut rt, "picture-archivist", bar, true);
        drawn(&mut rt, "picture-builder", window, false);
        drawn(&mut rt, "picture-builder", bar, false);
        drawn(&mut rt, "mark-scribe", window, true);
        drawn(&mut rt, "mark-surveyor", window, false);

        tap(&mut rt, "thread-subscribers");
        for _ in 0..60 {
            rt.frame(1.0 / 60.0);
        }
        let line = |rt: &Runtime<State>, i: usize| rect(rt, &format!("thread-subscriber-{i}"));
        let (retired, configured) = (line(&rt, 1), line(&rt, 2));
        drawn(&mut rt, "picture-archivist", retired, true);
        drawn(&mut rt, "picture-builder", configured, false);
        let marked = line(&rt, 4);
        drawn(&mut rt, "mark-scribe", marked, true);
    }
}

#[test]
fn a_retired_role_is_not_offered_to_mention_pick_or_write_to() {
    let fake = fake(false);
    let nav: Nav = crate::client::nav::get(&*fake, "https://yard.example.ts.net").unwrap();
    let offered = Names::of(&nav).roles;
    assert!(offered.iter().any(|r| r == "builder"));
    assert!(!offered.iter().any(|r| r == "archivist" || r == "scribe"));
    assert!(!nav.role_ids().contains("archivist"));

    let mut rt = thread(&fake, WIDE);
    tap(&mut rt, "reply");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::Text("@".into()));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "reply-choice-builder"), "the list is open");
    assert!(!has(&rt, "reply-choice-archivist") && !has(&rt, "reply-choice-scribe"));

    let mut rt = runtime(&fake, crate::ui_tests::kept(crate::ui_tests::KEPT), WIDE);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, home_settled);
    assert!(has(&rt, "role-surveyor"));
    assert!(!has(&rt, "role-archivist") && !has(&rt, "role-scribe"));
    rt.update(|st, _| crate::ui::search::open(st));
    rt.frame(1.0 / 60.0);
    tap(&mut rt, "chip-from");
    rt.frame(1.0 / 60.0);
    let shown = texts(&rt);
    assert!(shown.iter().any(|t| t == "Mason"), "{shown:?}");
    assert!(
        !shown.iter().any(|t| t == "Lantern" || t == "Scribe"),
        "{shown:?}"
    );
}

/// The nav with only the roles `keep` configured, and every other one retired as "Old <id>".
fn retiring(keep: &[&str]) -> String {
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    let mut roles = nav["roles"].take();
    let roles = roles.as_object_mut().unwrap();
    nav["roles"] = json!({});
    for (id, role) in roles.iter_mut() {
        let kept = keep.contains(&id.as_str());
        if !kept {
            role["name"] = json!(format!("Old {id}"));
        }
        nav[if kept { "roles" } else { "retired" }][id] = role.take();
    }
    nav["direct"]
        .as_array_mut()
        .unwrap()
        .retain(|row| keep.iter().any(|id| row["role"] == *id));
    nav.to_string()
}

/// An open channel and an open thread take a nav that retires roles, the last configured one
/// too: what they wrote has the name it gives, and the open `@` list offers them no more.
#[test]
fn an_open_page_takes_a_nav_that_retires_a_role_and_one_that_retires_the_last() {
    let pages = [("compose-text", "choice"), ("reply", "reply-choice")];
    for (keep, (field, choice)) in [&["surveyor"][..], &[]]
        .into_iter()
        .flat_map(|keep| pages.map(|page| (keep, page)))
    {
        let fake = Arc::new(Fake::console());
        let mut rt = match field {
            "reply" => opened(&fake, PHONE, 10),
            _ => crate::ui::channel::tests::opened(&fake, PHONE, "channel-flaky-tests"),
        };
        tap(&mut rt, field);
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Text("@".into()));
        rt.frame(1.0 / 60.0);
        let offers = |rt: &Runtime<State>, id: &str| has(rt, &format!("{choice}-{id}"));
        assert!(
            offers(&rt, "flywheel") && offers(&rt, "surveyor"),
            "{field}"
        );
        let named = |rt: &Runtime<State>| texts(rt).iter().any(|t| t.contains("Old "));
        assert!(!named(&rt), "{field}");

        fake.serve("/api/nav", retiring(keep));
        rt.update(|st, _| {
            crate::ui::home::tick_nav(st);
        });
        until(&mut rt, |st| {
            crate::ui::home::nav_now(st).is_some_and(|nav| !nav.retired.is_empty())
        });
        rt.frame(1.0 / 60.0);
        let at = format!("{field}, configured {keep:?}");
        assert!(named(&rt), "{at}: {:?}", texts(&rt));
        assert!(offers(&rt, "all"), "{at}: the list is still open");
        assert!(!offers(&rt, "flywheel"), "{at}");
        assert_eq!(offers(&rt, "surveyor"), !keep.is_empty(), "{at}");
    }
}

#[test]
fn a_thread_with_a_retired_role_on_the_phone_and_the_mac() {
    for (size, name) in [(PHONE, "thread-retired-390"), (MAC, "thread-retired-1100")] {
        let mut rt = thread(&fake(true), size);
        compare(&mut rt, name);
    }
}
