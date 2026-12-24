use std::sync::Arc;

use ::image::ImageFormat;
use rune::Runtime;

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
    let fake = Fake::console();
    let mut nav: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    for (role, of) in nav["roles"].as_object_mut().unwrap() {
        of["picture"] = hash().into();
        fake.picture(role, &hash(), &stored());
    }
    nav["roles"][ROLE]["name"] = "The Coordinator".into();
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

fn full_size(rt: &mut Runtime<State>) -> Option<(u32, u32)> {
    read(rt, |st| match st.top() {
        Screen::Image(Image { origin, face: Some(face), .. }) => {
            full(origin, face).0.map(|p| p.size())
        }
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
    assert_eq!(full_size(rt), Some((600, 600)), "the stored picture, not the mark's");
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
    if role == ROLE { "The Coordinator".into() } else { home::id_name(role) }
}

#[test]
fn a_picture_in_the_role_list_opens_and_the_rest_of_its_row_opens_the_conversation() {
    for size in SIZES {
        let fake = pictured();
        let mut rt = at_home(&fake, size, true);
        let row = element(&rt, "role-coordinator").expect("the row");
        let face = element(&rt, "face-coordinator").expect("its picture");
        assert_eq!([face.rect[2], face.rect[3]], [22.0, 22.0], "no larger than the picture");
        opens_and_closes(&mut rt, "face-coordinator", "The Coordinator");
        // Just beside the picture, above it, and the middle of the row: each is the row's.
        let [x, y, w, h] = face.rect;
        let [rx, ry, rw, rh] = row.rect;
        for (px, py) in [(x + w + 3.0, y + h / 2.0), (x + w / 2.0, ry + 2.0), (rx + rw / 2.0, ry + rh / 2.0)] {
            let mut rt = at_home(&fake, size, true);
            click_at(&mut rt, px, py);
            assert_eq!(viewing(&mut rt), None);
            assert!(
                read(&mut rt, |st| st.open().any(|s| matches!(s, Screen::Channel(c) if c.place == channel::Place::Role(ROLE.into())))),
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
            st.open().any(|s| matches!(s, Screen::Channel(c) if matches!(c.read, channel::Read::Ready)))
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
        let mut rt = at_home(&fake, size, true);
        rt.update(|st, _| thread::open(st, KEPT.into(), 10, "Opened".into()));
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_)))
        });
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
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Sheet(_))), "back on the sheet");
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
        assert!(read(&mut rt, |st| st.open().any(|s| matches!(s, Screen::Channel(_)))));
    }
}

#[test]
fn voice_over_finds_the_row_as_one_stop_with_view_picture_on_it() {
    let fake = pictured();
    let rt = at_home(&fake, PHONE, true);
    let tree = rt.accessibility_json().to_string();
    assert!(tree.contains("View picture"), "{tree}");
    assert!(!tree.contains("The Coordinator, picture"), "{tree}");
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
    let shared = crate::ui::image::share::shared();
    let file = shared.last().expect("a file shared");
    assert_eq!(file.file_name().and_then(|n| n.to_str()), Some("The Coordinator.png"));
    assert_eq!(std::fs::read(file).unwrap(), stored());
}

#[test]
fn the_share_name_ends_as_the_bytes_call_for() {
    assert_eq!(file_name("Design", &[0xff, 0xd8, 0xff, 0]), "Design.jpg");
    assert_eq!(file_name("Design", b"RIFF....WEBP"), "Design.webp");
    assert_eq!(file_name("Design", b"\x89PNG\r\n\x1a\n"), "Design.png");
}
