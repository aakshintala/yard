use std::sync::Arc;

use ::image::ImageFormat;
use rune::Runtime;
use rune::rune_a11y::{Action, ActionData};

use super::*;
use crate::fixtures::Fake;
use crate::ui::{channel, home, thread};
use crate::ui_tests::{
    KEPT, PHONE, WIDE, element, has, home_settled, kept, on_screen, read, runtime, tap, until,
};

const SIZES: [(f32, f32); 2] = [PHONE, WIDE];
const ROLE: &str = "coordinator";

fn hash() -> String {
    crate::pictures::sha256_hex(&stored())
}

/// The stored picture: larger than a mark is decoded at.
fn stored() -> Vec<u8> {
    crate::pictures::tests::picture(600, 600, false, ImageFormat::Png)
}

/// A console where every role has [`stored`] as its picture, and `coordinator` a display name.
fn pictured() -> Arc<Fake> {
    pictured_with(|_| {})
}

/// [`pictured`], with `change` made to `coordinator`'s row under Direct.
fn pictured_with(change: impl Fn(&mut serde_json::Value)) -> Arc<Fake> {
    let fake = Fake::console();
    let mut nav: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    for (role, of) in nav["roles"].as_object_mut().unwrap() {
        of["picture"] = hash().into();
        fake.picture(role, &hash(), &stored());
    }
    nav["roles"][ROLE]["name"] = "The Coordinator".into();
    for row in nav["direct"].as_array_mut().unwrap() {
        if row["role"] == ROLE {
            change(row);
        }
    }
    fake.serve("/api/nav", nav.to_string());
    Arc::new(fake)
}

fn at_home(fake: &Arc<Fake>, size: (f32, f32), pictures: bool) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    if pictures {
        until(&mut rt, |st| st.tried >= 1);
    }
    frames(&mut rt);
    rt
}

fn frames(rt: &mut Runtime<State>) {
    rt.frame(1.0 / 60.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

/// Presses the first of `key` in view: every post of one role keys its picture alike.
#[track_caller]
fn press(rt: &mut Runtime<State>, key: &str) {
    frames(rt);
    let [x, y, w, h] = on_screen(rt)
        .into_iter()
        .filter(|e| e.key.as_deref() == Some(key))
        .map(|e| e.visible)
        .find(|v| v[2] > 0.0 && v[3] > 0.0)
        .unwrap_or_else(|| panic!("{key:?} is not in view"));
    click_at(rt, x + w / 2.0, y + h / 2.0);
}

fn click_at(rt: &mut Runtime<State>, x: f32, y: f32) {
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frames(rt);
}

/// The title of the picture on top, if one is.
fn viewing(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| match st.top() {
        Screen::Image(i) if i.face.is_some() => Some(i.name.clone()),
        _ => None,
    })
}

fn in_conversation(rt: &mut Runtime<State>) -> bool {
    read(rt, |st| {
        st.open().any(
            |s| matches!(s, Screen::Channel(c) if c.place == channel::Place::Role(ROLE.into())),
        )
    })
}

fn full_size(rt: &mut Runtime<State>) -> Option<(u32, u32)> {
    read(rt, |st| match st.top() {
        Screen::Image(Image {
            origin,
            face: Some(face),
            ..
        }) => full(origin, face).0.map(|p| p.size()),
        _ => None,
    })
}

fn loaded(st: &State) -> bool {
    matches!(st.top(), Screen::Image(Image { origin, face: Some(f), .. }) if full(origin, f).0.is_some())
}

fn failed(st: &State) -> bool {
    matches!(st.top(), Screen::Image(Image { origin, face: Some(f), .. }) if full(origin, f).1)
}

/// Opens `key`'s picture, checks the whole stored one shows under `title`, and goes back.
#[track_caller]
fn opens_and_closes(rt: &mut Runtime<State>, key: &str, title: &str) {
    press(rt, key);
    assert_eq!(viewing(rt).as_deref(), Some(title));
    until(rt, loaded);
    frames(rt);
    assert_eq!(
        full_size(rt),
        Some((600, 600)),
        "the stored picture, not the mark's"
    );
    assert!(has(rt, "image-share") && has(rt, "image-full"));
    rt.update(|st, _| crate::ui::back(st));
    frames(rt);
    assert_eq!(viewing(rt), None);
}

/// The first picture control on the screen, and its role.
#[track_caller]
fn first_face(rt: &Runtime<State>) -> (String, String) {
    let key = on_screen(rt)
        .into_iter()
        .filter(|e| e.visible[2] > 0.0 && e.visible[3] > 0.0)
        .find_map(|e| e.key.filter(|k| k.starts_with("face-")))
        .expect("a picture to press");
    let role = key["face-".len()..].to_owned();
    (key, role)
}

fn title(role: &str) -> String {
    if role == ROLE {
        "The Coordinator".into()
    } else {
        home::id_name(role)
    }
}

#[test]
fn a_picture_in_the_role_list_opens_and_the_rest_of_its_row_opens_the_conversation() {
    for size in SIZES {
        let fake = pictured();
        let mut rt = at_home(&fake, size, true);
        let row = element(&rt, "role-coordinator").expect("the row");
        let face = element(&rt, "face-coordinator").expect("its picture");
        assert_eq!(
            [face.rect[2], face.rect[3]],
            [22.0, 22.0],
            "no larger than the picture"
        );
        opens_and_closes(&mut rt, "face-coordinator", "The Coordinator");
        // Just beside the picture, above it, and the middle of the row: each is the row's.
        let [x, y, w, h] = face.rect;
        let [rx, ry, rw, rh] = row.rect;
        for (px, py) in [
            (x + w + 3.0, y + h / 2.0),
            (x + w / 2.0, ry + 2.0),
            (rx + rw / 2.0, ry + rh / 2.0),
        ] {
            let mut rt = at_home(&fake, size, true);
            click_at(&mut rt, px, py);
            assert_eq!(viewing(&mut rt), None);
            assert!(
                in_conversation(&mut rt),
                "({px}, {py}) opens the conversation"
            );
        }
    }
}

#[test]
fn a_picture_in_a_direct_message_opens() {
    for size in SIZES {
        let fake = pictured();
        let mut rt = at_home(&fake, size, true);
        rt.update(|st, _| channel::open(st, channel::Place::Role(ROLE.into())));
        until(&mut rt, |st| {
            st.open()
                .any(|s| matches!(s, Screen::Channel(c) if matches!(c.read, channel::Read::Ready)))
        });
        frames(&mut rt);
        let (key, role) = first_face(&rt);
        opens_and_closes(&mut rt, &key, &title(&role));
    }
}

#[test]
fn a_picture_on_a_thread_s_post_opens() {
    for size in SIZES {
        let fake = pictured();
        // Without the machines at its foot, which scroll the picture off the phone.
        let mut t: serde_json::Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                .unwrap();
        t["role_machines"] = serde_json::json!([]);
        fake.serve("/api/topics/10", t.to_string());
        let mut rt = at_home(&fake, size, true);
        rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_))),
        );
        frames(&mut rt);
        let button = element(&rt, "face-design").expect("a picture on a post");
        assert_eq!(button.role, "button");
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Design, picture"), "{tree}");
        opens_and_closes(&mut rt, "face-design", "Design");
    }
}

#[test]
fn the_picture_at_the_head_of_a_role_s_sheet_opens() {
    for size in SIZES {
        let fake = pictured();
        let mut rt = at_home(&fake, size, true);
        rt.update(|st, _| crate::ui::sheet::open(st, ROLE));
        until(&mut rt, crate::ui::sheet::settled);
        frames(&mut rt);
        opens_and_closes(&mut rt, "face-coordinator", "The Coordinator");
        assert!(
            read(&mut rt, |st| matches!(st.top(), Screen::Sheet(_))),
            "back on the sheet"
        );
    }
}

#[test]
fn a_role_with_no_picture_has_nothing_to_open() {
    for size in SIZES {
        let fake = Arc::new(Fake::console());
        let mut rt = at_home(&fake, size, false);
        assert!(!has(&rt, "face-coordinator"));
        let tree = rt.accessibility_json().to_string();
        assert!(!tree.contains(", picture") && !tree.contains("View picture"));
        press(&mut rt, "mark-coordinator");
        assert_eq!(viewing(&mut rt), None);
        assert!(read(&mut rt, |st| st
            .open()
            .any(|s| matches!(s, Screen::Channel(_)))));
    }
}

#[test]
fn a_press_on_the_dot_at_the_picture_s_corner_opens_the_conversation() {
    type Change = fn(&mut serde_json::Value);
    let reading: Change = |row| {
        row["reading"] = true.into();
        row.as_object_mut().unwrap().remove("state");
    };
    let working: Change = |row| row["state"] = "working".into();
    for (change, dot) in [
        (reading, "running-coordinator"),
        (working, "working-coordinator"),
    ] {
        for size in SIZES {
            let fake = pictured_with(change);
            let mut rt = at_home(&fake, size, true);
            let face = element(&rt, "face-coordinator").expect("its picture").rect;
            let [x, y, w, h] = element(&rt, dot).expect("the dot").rect;
            // A point of the dot that lies over the picture too.
            let (px, py) = (x + w / 4.0, y + h / 4.0);
            assert!(
                px < face[0] + face[2] && py < face[1] + face[3],
                "{dot} is on the picture"
            );
            click_at(&mut rt, px, py);
            assert_eq!(viewing(&mut rt), None, "{dot}");
            assert!(in_conversation(&mut rt), "{dot} opens the conversation");
        }
    }
}

/// The accessibility node keyed `key` in `tree`.
fn node<'a>(tree: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
    if tree["key"] == key {
        return Some(tree);
    }
    tree["children"]
        .as_array()?
        .iter()
        .find_map(|c| node(c, key))
}

/// Whether anything under `node` can be acted on.
fn holds_a_control(node: &serde_json::Value) -> bool {
    node["children"].as_array().into_iter().flatten().any(|c| {
        let acts = c["actions"].as_array().into_iter().flatten();
        acts.into_iter().any(|a| a == "click" || a == "focus") || holds_a_control(c)
    })
}

#[test]
fn voice_over_finds_the_row_as_one_stop_with_view_picture_on_it() {
    for size in SIZES {
        let fake = pictured();
        let mut rt = at_home(&fake, size, true);
        let tree: serde_json::Value =
            serde_json::from_str(&rt.accessibility_json().to_string()).unwrap();
        let row = node(&tree, "role-coordinator").expect("the row's node");
        assert_eq!(row["role"], "button");
        assert!(!holds_a_control(row), "one stop: {row}");
        assert!(node(&tree, "face-coordinator").is_none(), "{tree}");
        let extra = row["customActions"].as_array().expect("its extra action");
        assert_eq!(extra.len(), 1, "{row}");
        assert_eq!(extra[0]["description"], "View picture");
        let id = i32::try_from(extra[0]["id"].as_i64().unwrap()).unwrap();

        assert!(rt.accessibility_action(
            "role-coordinator",
            Action::CustomAction,
            Some(ActionData::CustomAction(id)),
        ));
        frames(&mut rt);
        assert_eq!(viewing(&mut rt).as_deref(), Some("The Coordinator"));
        assert!(!in_conversation(&mut rt));

        let mut rt = at_home(&fake, size, true);
        assert!(rt.accessibility_action("role-coordinator", Action::Click, None));
        frames(&mut rt);
        assert_eq!(viewing(&mut rt), None);
        assert!(in_conversation(&mut rt));
    }
}

#[test]
fn the_small_picture_shows_until_the_full_one_arrives_and_stays_when_it_fails() {
    for size in SIZES {
        let fake = pictured();
        let mut rt = at_home(&fake, size, true);
        // The mark is drawn; the console now has no bytes for the full read.
        fake.picture(ROLE, &hash(), b"");
        press(&mut rt, "face-coordinator");
        // Drawn from the small one at once, whether or not the read has answered.
        assert!(has(&rt, "image-full"));
        until(&mut rt, failed);
        frames(&mut rt);
        assert!(has(&rt, "image-full") && has(&rt, "image-failed") && has(&rt, "image-retry"));
        assert!(!has(&rt, "image-share"));
        fake.picture(ROLE, &hash(), &stored());
        press(&mut rt, "image-retry");
        until(&mut rt, loaded);
        frames(&mut rt);
        assert!(!has(&rt, "image-failed") && has(&rt, "image-share"));
    }
}

#[test]
fn share_hands_over_the_stored_picture_under_the_display_name() {
    let fake = pictured();
    let mut rt = at_home(&fake, PHONE, true);
    press(&mut rt, "face-coordinator");
    until(&mut rt, loaded);
    frames(&mut rt);
    tap(&mut rt, "image-share");
    #[cfg(target_os = "linux")]
    {
        assert_eq!(
            rt.file_dialog().unwrap().1.file_name.as_deref(),
            Some("The Coordinator.png")
        );
        let file = std::env::temp_dir().join(format!("yard-face-save-{}.png", std::process::id()));
        rt.resolve_file_dialog(Some(file.clone())).unwrap();
        rt.frame(1.0 / 60.0);
        assert_eq!(std::fs::read(&file).unwrap(), stored());
        std::fs::remove_file(&file).ok();
        tap(&mut rt, "image-share");
        rt.resolve_file_dialog(None).unwrap();
        rt.frame(1.0 / 60.0);
        assert!(!file.exists());
        tap(&mut rt, "image-share");
        let invalid = file.join("missing");
        rt.resolve_file_dialog(Some(invalid.clone())).unwrap();
        rt.frame(1.0 / 60.0);
        assert!(!invalid.exists());
        assert_eq!(
            read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())).as_deref(),
            Some("Couldn't share The Coordinator.png")
        );
    }
    #[cfg(not(target_os = "linux"))]
    {
        let shared = crate::ui::image::share::shared();
        let file = shared.last().expect("a file shared");
        assert_eq!(
            file.file_name().and_then(|n| n.to_str()),
            Some("The Coordinator.png")
        );
        assert_eq!(std::fs::read(file).unwrap(), stored());
    }
}

#[test]
fn the_share_name_ends_as_the_bytes_call_for() {
    assert_eq!(file_name("Design", &[0xff, 0xd8, 0xff, 0]), "Design.jpg");
    assert_eq!(file_name("Design", b"RIFF....WEBP"), "Design.webp");
    assert_eq!(file_name("Design", b"\x89PNG\r\n\x1a\n"), "Design.png");
}

#[test]
fn a_close_up_is_drawn_small_and_the_full_picture_is_read_only_when_opened() {
    let full = crate::pictures::tests::picture(500, 500, false, ImageFormat::Png);
    let close = crate::pictures::tests::picture(300, 300, false, ImageFormat::Png);
    let (full_hash, close_hash) = (
        crate::pictures::sha256_hex(&full),
        crate::pictures::sha256_hex(&close),
    );
    for size in SIZES {
        let fake = pictured();
        let mut nav: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"][ROLE]["picture"] = full_hash.clone().into();
        nav["roles"][ROLE]["small"] = close_hash.clone().into();
        fake.picture(ROLE, &full_hash, &full);
        fake.small_picture(ROLE, &close_hash, &close);
        fake.serve("/api/nav", nav.to_string());
        let mut rt = at_home(&fake, size, false);
        until(&mut rt, |_| mark::landed(&close_hash));
        frames(&mut rt);
        assert!(element(&rt, "picture-coordinator").is_some());
        let full_url = format!("/api/pictures/{ROLE}?v={full_hash}");
        let asked = |url: &str| fake.asked().iter().any(|a| a.ends_with(url));
        assert!(asked(&format!("{ROLE}?small=1&v={close_hash}")));
        assert!(!asked(&full_url), "not before it is opened");
        press(&mut rt, "face-coordinator");
        until(&mut rt, loaded);
        assert_eq!(full_size(&mut rt), Some((500, 500)));
        assert!(asked(&full_url));
    }
}
