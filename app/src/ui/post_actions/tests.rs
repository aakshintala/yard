//! A post's actions (console-api.md, Screens, "A post's actions", "Reactions", "Quoting a part
//! of a post", "The thread's bar"), on the fixtures' thread 90 (the coordinator's direct
//! thread): post 90, the owner's root with the owner's "+1", and post 91, the coordinator's reply with none.

use std::sync::Arc;

use rune::{Color, Key, Runtime, TouchPhase};
use serde_json::{Value, json};

use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui::Screen;
use crate::ui::channel::Place;
use crate::ui::thread::tests::opened;
use crate::ui_tests::{
    KEPT, MAC, PHONE, WIDE, compare, has, home_ready, inbox, press, read, rect, texts,
    unread_filter, until,
};

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

/// The writes whose address ends with `tail`, by method and body.
fn writes(fake: &Fake, tail: &str) -> Vec<(Method, Value)> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with(tail))
        .map(|(m, _, body)| (m, serde_json::from_slice(&body).unwrap_or(Value::Null)))
        .collect()
}

/// Frames until a write ends with `tail`.
fn wrote(rt: &mut Runtime<State>, fake: &Fake, tail: &str) -> Vec<(Method, Value)> {
    for _ in 0..600 {
        let found = writes(fake, tail);
        if !found.is_empty() {
            return found;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no write to {tail}: {:?}", fake.written());
}

fn hover(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    frames(rt, 2);
}

/// The tooltip drawn after hovering the element keyed `key`.
fn tooltip(rt: &mut Runtime<State>, key: &str) -> Option<String> {
    hover(rt, key);
    rt.frame(rt.help_delay);
    rt.frame(0.5);
    rt.help_tooltip().map(|(text, _)| text.to_owned())
}

fn name(rt: &Runtime<State>, key: &str) -> Option<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.accessible_name)
}

/// The corner radius drawn on the element keyed `key`.
fn radius(rt: &Runtime<State>, key: &str) -> Option<f32> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .map(|e| e.radius)
}

/// The height and the corner radius drawn on the element keyed `key`. The stored radius may be
/// larger than half the height, which the renderer clamps, so the radius is the clamped one.
fn pill(rt: &Runtime<State>, key: &str) -> (f32, f32) {
    let e = crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .expect(key);
    let [_, _, w, h] = e.rect;
    (h, e.radius.min(w.min(h) / 2.0))
}

/// The colour rendered at `dx` points across from the middle of the element keyed `key` and `dy`
/// points down from its top, as `[r, g, b]`.
fn pixel(rt: &mut Runtime<State>, key: &str, dx: f32, dy: f32) -> [u8; 3] {
    let screen = rect(rt, "kit-root");
    let [x, y, w, _] = rect(rt, key);
    let (pw, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = pw as f32 / screen[2];
    let px = ((x + w / 2.0 + dx) * scale) as u32;
    let py = ((y + dy) * scale) as u32;
    let i = ((py * pw + px) * 4) as usize;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

fn keys(rt: &Runtime<State>) -> Vec<String> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .filter_map(|e| e.key)
        .collect()
}

fn thread(st: &State) -> Option<&crate::ui::thread::Thread> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Thread(t) => Some(t),
        _ => None,
    })
}

fn quoting(rt: &mut Runtime<State>) -> Option<u64> {
    read(rt, |st| thread(st).and_then(|t| t.quoting))
}

fn draft(rt: &mut Runtime<State>) -> String {
    read(rt, |st| {
        thread(st).map(|t| t.draft.text.clone()).unwrap_or_default()
    })
}

/// The key of the field holding focus: the keyed element whose path holds the focused one.
fn focused(rt: &Runtime<State>) -> Option<String> {
    let path = crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.focused)?
        .path;
    ["reply", "compose-text", "emoji-search", "thread-title"]
        .into_iter()
        .find(|k| {
            path.split(|c: char| !(c.is_alphanumeric() || c == '-'))
                .any(|p| p == *k)
        })
        .map(str::to_owned)
}

/// A long press: held past half a second.
fn long_press(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for _ in 0..45 {
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x, y, 0.8);
    frames(rt, 2);
}

/// A swipe right across `key`, starting `from` points in from its left, on its first line (an
/// image lower down takes a touch of its own).
fn swipe_right(rt: &mut Runtime<State>, key: &str, from: f32) {
    let [x, y, _, h] = rect(rt, key);
    let (x, y) = (x + from, y + (h / 2.0).min(20.0));
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for i in 1..=15 {
        rt.touch(
            1,
            TouchPhase::Moved,
            x + 20.0 * i as f32,
            y,
            0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x + 300.0, y, 0.3);
    frames(rt, 30);
}

/// Thread `id`, an ordinary one (three members, so not a direct thread): its root `id + 1` and its
/// reply `id + 2`, saying `root` and `reply`.
fn ordinary(fake: &Fake, id: u64, root: &str, reply: &str) {
    ordinary_by(fake, id, "owner", root, reply);
}

/// [`ordinary`], with the root `by` another than the owner.
fn ordinary_by(fake: &Fake, id: u64, by: &str, root: &str, reply: &str) {
    fake.serve(
        &format!("/api/topics/{id}"),
        json!({"id": id, "title": "Code", "state": "open",
        "members": ["design", "owner", "coordinator"],
        "posts": [
            {"id": id + 1, "at": 1_796_209_800_000_i64, "sender": by, "kind": "note", "text": root},
            {"id": id + 2, "at": 1_796_209_860_000_i64, "sender": "design", "kind": "reply", "text": reply},
        ]})
        .to_string(),
    );
}

/// The identities channel, whose entries are drawn as entries, with the owner's "+1" on thread
/// 75's root (the fixtures carry no reaction on a channel's entry).
fn general(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    general_with(fake, size, |_| {})
}

/// `general`, with `edit` changing thread 75's row in the page.
fn general_with(fake: &Arc<Fake>, size: (f32, f32), edit: impl Fn(&mut Value)) -> Runtime<State> {
    let query = "work=identities&state=any&order=started";
    let mut page: Value = serde_json::from_str(&crate::fixtures::topics::page(
        crate::fixtures::topics::THREADS,
        query,
    ))
    .expect("the fixture is JSON");
    for t in page["topics"].as_array_mut().unwrap() {
        if t["id"] == 75 {
            t["reactions"] = json!([{"emoji": "+1", "by": ["owner"]}]);
            edit(t);
        }
    }
    fake.serve(&format!("/api/topics?{query}"), page.to_string());
    let mut rt = crate::ui_tests::runtime(fake, crate::ui_tests::kept(KEPT), size);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_settled);
    rt.update(|st, _| {
        let place = Place::Channel(
            crate::client::topics::Channel::Work("identities".into()),
            "identities".into(),
        );
        crate::ui::channel::open(st, place)
    });
    for _ in 0..600 {
        if has(&rt, "acts-entry-75") {
            return rt;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no entry 75: {:?}", keys(&rt));
}

#[test]
fn a_quote_puts_each_line_after_a_marker_and_ends_with_an_empty_line() {
    assert_eq!(quote("one\ntwo"), "> one\n> two\n\n");
    let long = "word ".repeat(1000);
    let cut = quote(&long);
    assert!(cut.len() <= 2000, "{}", cut.len());
    assert!(cut.ends_with("> …\n\n"), "{cut:?}");
}

#[test]
fn share_names_who_said_it_where_and_carries_no_link() {
    let shared = share_text("About two hours.", "Coordinator", "General");
    assert_eq!(shared, "> About two hours.\n\n— Coordinator, in General");
    assert!(!shared.contains("http"));
}

#[test]
fn forward_links_the_original_post() {
    let url = link(KEPT, 90, 91);
    assert_eq!(url, format!("{KEPT}/#inbox/topic/90/post/91"));
    assert_eq!(
        forwarded("> a\n\n", "Coordinator", "General", &url),
        format!("> a\n\n[Forwarded from Coordinator in General]({url})")
    );
}

#[test]
fn on_the_mac_hovering_a_post_shows_its_bar_each_button_named_with_a_tooltip() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    assert!(!has(&rt, "acts-91-bar"));
    hover(&mut rt, "acts-91");
    assert!(has(&rt, "acts-91-bar"), "{:?}", keys(&rt));
    // A pill over the post's top-right corner: 30 points tall or less, its corners half its height.
    let [bx, by, bw, bh] = rect(&rt, "acts-91-bar");
    let [px, py, pw, _] = rect(&rt, "acts-91-row");
    assert!(bh <= 30.0, "the bar is {bh} points tall");
    assert_eq!(radius(&rt, "acts-91-bar"), Some(bh / 2.0));
    assert!(
        by < py && by + bh > py,
        "the bar does not overlap the post's top"
    );
    assert!(
        bx + bw > px + pw / 2.0 && bx > px,
        "the bar is not at the right"
    );
    for (key, named) in [
        ("react-+1", "React with +1"),
        ("react-thumbs up", "React with thumbs up"),
        ("react-eyes", "React with eyes"),
        ("add", "Add reaction"),
        ("reply", "Reply in thread"),
        ("forward", "Forward"),
        ("more", "More"),
    ] {
        assert_eq!(name(&rt, &format!("acts-91-{key}")).as_deref(), Some(named));
    }
    assert_eq!(
        tooltip(&mut rt, "acts-91-forward").as_deref(),
        Some("Forward")
    );
}

#[test]
fn a_quick_reaction_reacts_in_one_press_and_draws_a_chip() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-react-thumbs up");
    frames(&mut rt, 2);
    let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
    assert_eq!(sent, vec![(Method::Json, json!({"emoji": "👍"}))]);
    assert_eq!(
        name(&rt, "acts-91-chip-0").as_deref(),
        Some("👍 1, you reacted")
    );
}

#[test]
fn pressing_the_owners_chip_takes_the_reaction_away() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    assert_eq!(
        name(&rt, "acts-90-chip-0").as_deref(),
        Some("+1 1, you reacted")
    );
    crate::ui_tests::tap(&mut rt, "acts-90-chip-0");
    frames(&mut rt, 2);
    let sent = wrote(&mut rt, &fake, "/api/posts/90/reactions");
    assert_eq!(sent, vec![(Method::Delete, json!({"emoji": "+1"}))]);
    assert!(!has(&rt, "acts-90-chip-0"));
}

#[test]
fn on_the_mac_hovering_a_chip_names_who_reacted() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    assert_eq!(tooltip(&mut rt, "acts-90-chip-0").as_deref(), Some("You"));
}

#[test]
fn a_chip_is_a_pill_as_tall_as_its_button_at_every_text_size() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    let (h0, _) = pill(&rt, "acts-90-chip-0");
    // The owner's "+1" on post 90, at the default and at larger text sizes: the kit's button grows
    // with the text, so its corners must follow its height, not a fixed 24 points.
    for scale in [1.0, 1.5, 2.0] {
        rt.set_system_text_scale(scale);
        frames(&mut rt, 2);
        let (h, r) = pill(&rt, "acts-90-chip-0");
        assert_eq!(r, h / 2.0, "at text scale {scale}: height {h}, radius {r}");
        if scale > 1.0 {
            assert!(
                h > h0,
                "text scale {scale} did not grow the chip: {h} <= {h0}"
            );
        }
    }
}

#[test]
fn a_chip_keeps_the_owners_tint_and_every_chip_has_the_same_hairline_ring() {
    let fake = Arc::new(Fake::console());
    let mut rt = general_with(&fake, WIDE, |t| {
        t["reactions"] = json!([
            {"emoji": "+1", "by": ["owner"]},
            {"emoji": "🎉", "by": ["design"]},
        ]);
    });
    frames(&mut rt, 2);
    let (mine, other) = ("acts-entry-75-chip-0", "acts-entry-75-chip-1");
    let k = crate::ui::theme::kit(false);
    // The owner's chip is the kit's neutral button, so its fill is the neutral button's colour.
    assert_eq!(
        pixel(&mut rt, mine, 0.0, 3.0),
        rgb(k.c.bg_button_neutral),
        "the owner's chip lost its fill"
    );
    // Both chips have the same hairline ring, a point inside the edge, and it shows against the fill.
    let ring = pixel(&mut rt, mine, 0.0, 0.5);
    assert_eq!(ring, pixel(&mut rt, other, 0.0, 0.5), "the rings differ");
    assert_ne!(
        ring,
        rgb(k.c.bg_button_neutral),
        "the owner's chip has no ring"
    );
}

/// A kit colour as the `[r, g, b]` a render gives, its alpha dropped.
fn rgb(c: Color) -> [u8; 3] {
    let h = c.hex();
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).expect("a hex colour");
    [byte(1), byte(3), byte(5)]
}

#[test]
fn on_the_iphone_many_chips_on_an_entry_are_pills_and_wrap_inside_the_row() {
    let fake = Arc::new(Fake::console());
    let emoji = [
        "👍", "🎉", "🚀", "👀", "❤️", "😂", "🙏", "✅", "🔥", "💯", "😄", "🤔",
    ];
    let many: Vec<Value> = emoji
        .iter()
        .map(|e| json!({"emoji": e, "by": ["owner", "design"]}))
        .collect();
    let mut rt = general_with(&fake, PHONE, |t| t["reactions"] = json!(many));
    frames(&mut rt, 2);
    let [rx, _, rw, _] = rect(&rt, "acts-entry-75-chips");
    let mut lines: Vec<f32> = Vec::new();
    for i in 0..emoji.len() {
        let key = format!("acts-entry-75-chip-{i}");
        let [x, y, w, _] = rect(&rt, &key);
        let (h, r) = pill(&rt, &key);
        assert_eq!(r, h / 2.0, "{key}: height {h}, radius {r}");
        assert!(
            x >= rx && x + w <= rx + rw,
            "{key} runs past the post: {x} {w} in {rx} {rw}"
        );
        if !lines.iter().any(|l| (l - y).abs() < 1.0) {
            lines.push(y);
        }
    }
    assert!(lines.len() > 1, "twelve chips stay on one line: {lines:?}");
}

#[test]
fn a_right_click_more_and_the_menu_key_open_one_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    let mac = ["menu-reply", "menu-copy", "menu-link", "menu-share"];
    // A right click.
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(mac.iter().all(|k| has(&rt, k)), "{:?}", keys(&rt));
    // Quote only with text selected; Forward comes after Reply, as on the iPhone.
    assert!(!has(&rt, "menu-quote") && has(&rt, "menu-forward"));
    let shown: Vec<String> = texts(&rt);
    let at = |w: &str| shown.iter().position(|t| t == w).unwrap();
    assert!(at("Reply") < at("Forward") && at("Forward") < at("Copy text"));
    assert!(at("Copy text") < at("Copy link"));
    assert!(at("Copy link") < at("Share…"));
    press(&mut rt, Key::Escape);
    frames(&mut rt, 2);
    assert!(!has(&rt, "menu-reply"));
    // ⋮ on the bar opens the same menu.
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-more");
    frames(&mut rt, 2);
    assert!(mac.iter().all(|k| has(&rt, k)), "{:?}", keys(&rt));
    press(&mut rt, Key::Escape);
    frames(&mut rt, 2);
    assert!(!has(&rt, "menu-reply"));
    // The menu key opens it too, with focus in a post (here on post 90's chip).
    rt.update(|_, tx| tx.focus("acts-90-chip-0", true));
    frames(&mut rt, 2);
    // Focus in a post shows its bar, as hover does.
    assert!(has(&rt, "acts-90-bar"), "{:?}", keys(&rt));
    press(&mut rt, Key::ContextMenu);
    frames(&mut rt, 2);
    assert!(mac.iter().all(|k| has(&rt, k)), "{:?}", keys(&rt));
}

#[test]
fn with_text_selected_the_mac_offers_quote_above_it_and_in_the_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    assert!(has(&rt, "quote-91"), "{:?}", keys(&rt));
    assert!(rect(&rt, "quote-91")[1] < rect(&rt, "body-91")[1]);
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-quote"));
    crate::ui_tests::tap(&mut rt, "menu-quote");
    frames(&mut rt, 2);
    assert_eq!(draft(&mut rt), "> About two hours.\n\n");
    assert_eq!(quoting(&mut rt), Some(91));
}

#[test]
fn quote_goes_after_what_the_box_holds_and_the_reply_answers_the_last_post_quoted() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    rt.update(|st, _| {
        if let Some(Screen::Thread(t)) = st.screens.iter_mut().map(|(_, s)| s).last() {
            t.draft.text = "Before".into();
        }
    });
    rt.update(|_, tx| tx.select_all_text("body-91"));
    frames(&mut rt, 2);
    // On the iPhone Quote sits just under the selection.
    assert!(rect(&rt, "quote-91")[1] > rect(&rt, "body-91")[1]);
    crate::ui_tests::tap(&mut rt, "quote-91");
    frames(&mut rt, 2);
    assert_eq!(draft(&mut rt), "Before\n\n> About two hours.\n\n");
    assert_eq!(quoting(&mut rt), Some(91));
    assert_eq!(focused(&rt).as_deref(), Some("reply"));
}

#[test]
fn reply_in_thread_on_a_post_answers_it_and_the_reply_carries_reply_to() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-reply");
    frames(&mut rt, 2);
    assert_eq!(quoting(&mut rt), Some(91));
    assert_eq!(focused(&rt).as_deref(), Some("reply"));
    for c in "Thanks".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    press(&mut rt, Key::Enter);
    let sent = wrote(&mut rt, &fake, "/api/topics/90/reply");
    assert_eq!(sent[0].1["reply_to"], json!(91), "{sent:?}");
}

#[test]
fn on_the_iphone_a_swipe_right_on_a_post_replies() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    swipe_right(&mut rt, "acts-91", 60.0);
    assert_eq!(quoting(&mut rt), Some(91));
    // The system's back swipe from the edge still goes back.
    rt.touch(1, TouchPhase::Started, 5.0, 320.0, 0.0);
    rt.touch(1, TouchPhase::Moved, 105.0, 320.0, 0.4);
    rt.frame(0.4);
    rt.touch(1, TouchPhase::Moved, 205.0, 320.0, 0.8);
    rt.frame(0.4);
    rt.touch(1, TouchPhase::Ended, 205.0, 320.0, 1.0);
    frames(&mut rt, 60);
    assert!(read(&mut rt, |st| !matches!(st.top(), Screen::Thread(_))));
}

/// A coasting thread's selectable reply text can hand a horizontal drag to its reply row.
#[test]
fn a_swipe_on_selectable_reply_text_during_a_coast_can_reply() {
    fn gesture(
        rt: &mut Runtime<State>,
        moves: usize,
        step: (f32, f32),
        dt: f64,
    ) -> (usize, usize, Option<u64>) {
        let [x, y, _, h] = rect(rt, "body-91");
        let (x, y) = (x + 10.0, y + (h / 2.0).min(20.0));
        drop(rt.take_haptics());
        rt.touch(1, TouchPhase::Started, x, y, 0.0);
        frames(rt, 1);
        for i in 1..=moves {
            rt.touch(
                1,
                TouchPhase::Moved,
                x + step.0 * i as f32,
                y + step.1 * i as f32,
                dt * i as f64,
            );
            frames(rt, 1);
        }
        let held = rt.take_haptics().len();
        rt.touch(
            1,
            TouchPhase::Ended,
            x + step.0 * moves as f32,
            y + step.1 * moves as f32,
            dt * moves as f64,
        );
        frames(rt, 20);
        (held, held + rt.take_haptics().len(), quoting(rt))
    }
    for (moves, step, dt, expected) in [
        (2, (10.0, 0.0), 0.01, (0, 1, Some(91))),
        (8, (2.5, 0.0), 0.0025, (0, 1, Some(91))),
        (13, (5.0, 0.0), 0.1, (1, 1, Some(91))),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, PHONE, 90);
        assert_eq!(gesture(&mut rt, 4, (10.0, 30.0), 0.01), (0, 0, None));
        let offset = rect(&rt, "body-91")[1];
        frames(&mut rt, 1);
        assert_ne!(
            rect(&rt, "body-91")[1],
            offset,
            "the list must still be coasting"
        );
        assert_eq!(gesture(&mut rt, moves, step, dt), expected);
    }
}

#[test]
fn a_swipe_inside_a_block_that_scrolls_sideways_scrolls_it_and_does_not_reply() {
    let fake = Arc::new(Fake::console());
    let wide = "x".repeat(400);
    let posts = json!({"id": 600, "title": "Code", "state": "open",
    "members": ["design", "owner"],
    "posts": [
        {"id": 601, "at": 1_796_209_800_000_i64, "sender": "owner", "kind": "note", "text": "Root"},
        {"id": 602, "at": 1_796_209_860_000_i64, "sender": "design", "kind": "reply",
         "text": format!("```\n{wide}\n```")},
    ]});
    fake.serve("/api/topics/600", posts.to_string());
    let mut rt = opened(&fake, PHONE, 600);
    // The block's box, and how far it is scrolled (the offset the runtime keeps by its key).
    let sideways = |rt: &Runtime<State>| {
        let block = crate::ui_tests::on_screen(rt)
            .into_iter()
            .filter(|e| e.scroll_axes[0] && e.rect[1] >= rect(rt, "body-602")[1])
            .map(|e| e.rect)
            .next()
            .expect("a block that scrolls sideways");
        (block, rt.scroll_offset_f64("scroll").map_or(0.0, |o| o.0))
    };
    let (block, offset) = sideways(&rt);
    let (x, y) = (block[0] + block[2] - 40.0, block[1] + block[3] / 2.0);
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    for i in 1..=12 {
        rt.touch(
            1,
            TouchPhase::Moved,
            x - 20.0 * i as f32,
            y,
            0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    // The block scrolled with the finger.
    assert!(
        sideways(&rt).1 > offset,
        "{} then {}",
        offset,
        sideways(&rt).1
    );
    for i in 1..=12 {
        rt.touch(
            1,
            TouchPhase::Moved,
            x - 240.0 + 20.0 * i as f32,
            y,
            0.3 + 0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, TouchPhase::Ended, x, y, 0.6);
    frames(&mut rt, 30);
    assert_eq!(quoting(&mut rt), None);
}

#[test]
fn on_the_iphone_a_table_cell_with_a_sentence_wraps_inside_the_screen() {
    let fake = Arc::new(Fake::console());
    let sentence =
        "The deploy waits for the owner to approve the change before it starts on the box.";
    let posts = json!({"id": 600, "title": "Table", "state": "open",
    "members": ["design", "owner"],
    "posts": [
        {"id": 601, "at": 1_796_209_800_000_i64, "sender": "owner", "kind": "note", "text": "Root"},
        {"id": 602, "at": 1_796_209_860_000_i64, "sender": "design", "kind": "reply",
         "text": format!("| Step | What happens |\n|---|---|\n| Wait | {sentence} |")},
    ]});
    fake.serve("/api/topics/600", posts.to_string());
    let rt = opened(&fake, PHONE, 600);
    let [bx, _, bw, _] = rect(&rt, "body-602");
    let cell = |words: &str| {
        rt.elements()
            .into_iter()
            .find(|e| e.text.as_deref() == Some(words))
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("no {words:?}"))
    };
    let [sx, _, sw, sh] = cell(sentence);
    let [_, _, _, one_line] = cell("Wait");
    assert!(
        sx + sw <= bx + bw + 0.5 && sh > one_line * 1.5,
        "the sentence is {sw} by {sh} at {sx}; the body is {bw} at {bx}; a line is {one_line}"
    );
}

#[test]
fn thread_post_menus_mark_the_whole_thread_unread() {
    for (size, post) in [(PHONE, "acts-201"), (PHONE, "acts-202"), (WIDE, "acts-202")] {
        let fake = Arc::new(Fake::console());
        ordinary(&fake, 200, "Root", "Reply");
        let mut rt = opened(&fake, size, 200);
        if size == PHONE {
            long_press(&mut rt, post);
        } else {
            let [x, y, w, h] = rect(&rt, post);
            rt.secondary_down(x + w / 2.0, y + h / 2.0);
            rt.secondary_up(x + w / 2.0, y + h / 2.0);
            frames(&mut rt, 2);
        }
        assert!(has(&rt, "menu-unread"), "{post}: {:?}", keys(&rt));
        if post == "acts-202" {
            let drawing = if size == PHONE {
                "phone-thread-post-unread-menu"
            } else {
                "mac-thread-post-unread-menu"
            };
            compare(&mut rt, drawing);
        }
        crate::ui_tests::tap(&mut rt, "menu-unread");
        assert_eq!(
            wrote(&mut rt, &fake, "/api/topics/200/unread"),
            vec![(Method::Json, json!({}))]
        );
        until(&mut rt, |st| !matches!(st.top(), Screen::Thread(_)));
    }
}

#[test]
fn standing_conversation_post_menu_has_no_unread_action() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    long_press(&mut rt, "acts-91");
    assert!(
        !has(&rt, "menu-unread") && !has(&rt, "menu-read"),
        "{:?}",
        keys(&rt)
    );
}

#[test]
fn post_menu_uses_later_marks_and_keeps_the_thread_on_refusal() {
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 200, "Root", "Reply");
    let mut rt = opened(&fake, PHONE, 200);
    long_press(&mut rt, "acts-202");
    fake.answer_writes(500, r#"{"error":"no"}"#);
    crate::ui_tests::tap(&mut rt, "menu-unread");
    wrote(&mut rt, &fake, "/api/topics/200/unread");
    until(&mut rt, |st| {
        st.notice
            .as_ref()
            .is_some_and(|(line, _)| line == "Not sent: no")
    });
    assert!(read(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if !t.left)
    ));
    assert!(has(&rt, "acts-202"));

    fake.answer_writes(200, "{}");
    let body: Value = json!({"id":200,"title":"Code","state":"open",
        "direct_role":"design", "direct_in": 90, "marked":true, "mark":8,
        "posts":[{"id":201,"at":1796209800000_i64,"sender":"owner","kind":"note","text":"Root"},
                 {"id":202,"at":1796209860000_i64,"sender":"design","kind":"reply","text":"Reply"}]});
    fake.serve("/api/topics/200", body.to_string());
    let landed = read(&mut rt, |st| st.ran);
    rt.update(|st, _| crate::ui::thread::refresh(st, 200));
    until(&mut rt, move |st| st.ran > landed);
    long_press(&mut rt, "acts-202");
    assert!(has(&rt, "menu-read"), "{:?}", keys(&rt));
    crate::ui_tests::tap(&mut rt, "menu-read");
    until(&mut rt, |_| {
        writes(&fake, "/api/topics/200/seen")
            .iter()
            .any(|(_, b)| *b == json!({"post":202}))
    });
}

#[test]
fn on_the_iphone_a_long_press_shows_the_reaction_pill_above_the_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    long_press(&mut rt, "acts-91");
    for k in [
        "post-menu-reactions",
        "menu-react-+1",
        "menu-react-thumbs up",
        "menu-react-eyes",
        "menu-react-add",
        "menu-reply",
        "menu-forward",
        "menu-copy",
        "menu-link",
        "menu-share",
    ] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
    // The pill sits above the post, and no sheet opens. Post 91 sits low, so the menu goes above
    // the pill, clear of both.
    let [_, pill_y, _, pill_h] = rect(&rt, "post-menu-reactions");
    let [_, post_y, _, _] = rect(&rt, "acts-91-row");
    assert!(pill_h <= 44.0, "the pill is {pill_h} points tall");
    assert!(pill_y + pill_h <= post_y, "the pill overlaps the post");
    let [_, menu_y, _, menu_h] = rect(&rt, "post-menu-menu");
    assert!(
        menu_y + menu_h <= pill_y,
        "the menu overlaps the pill or the post"
    );
    assert_eq!(radius(&rt, "post-menu-reactions"), Some(pill_h / 2.0));
    assert!(
        keys(&rt).iter().all(|k| !k.contains("sheet")),
        "{:?}",
        keys(&rt)
    );
    for k in [
        "menu-react-+1",
        "menu-react-eyes",
        "menu-react-add",
        "menu-reply",
        "menu-share",
    ] {
        let [_, _, w, h] = rect(&rt, k);
        assert!(w >= 44.0 && h >= 44.0, "{k} is {w} by {h}");
    }
    crate::ui_tests::tap(&mut rt, "menu-react-eyes");
    let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
    assert_eq!(sent, vec![(Method::Json, json!({"emoji": "👀"}))]);
    // Post 90 is too tall for the menu on either side: it sits at the window's foot, clear of
    // the pill.
    long_press(&mut rt, "acts-90");
    let [_, pill_y, _, pill_h] = rect(&rt, "post-menu-reactions");
    let [_, menu_y, _, menu_h] = rect(&rt, "post-menu-menu");
    assert!(
        menu_y >= pill_y + pill_h && menu_y + menu_h <= PHONE.1,
        "menu at {menu_y}"
    );
    // A short root with room under it opens the menu there. More reply text leaves space for
    // the extra unread row. The root is not the owner's, so it has no Edit.
    ordinary_by(
        &fake,
        700,
        "coordinator",
        "Root",
        "Answer\nSecond line\nThird line\nFourth line\nFifth line\nSixth line\nSeventh line\nEighth line\nNinth line\nTenth line\nEleventh line",
    );
    let mut rt = opened(&fake, PHONE, 700);
    long_press(&mut rt, "acts-701");
    let [_, post_y, _, post_h] = rect(&rt, "acts-701-row");
    assert!(
        rect(&rt, "post-menu-menu")[1] >= post_y + post_h,
        "the menu is not under post 701: post {post_y} {post_h}, menu {:?}",
        rect(&rt, "post-menu-menu")
    );
}

/// On a short iPhone window the menu of a Direct message fits neither under a post nor above its
/// pill, whatever the post's place: it stays inside the window and clear of the pill, which stays
/// tappable and inside the window too.
#[test]
fn on_a_short_iphone_the_menu_stays_in_the_window_and_clear_of_the_pill() {
    let fake = Arc::new(Fake::console());
    let mut tried = 0;
    for height in (400..=640).step_by(8) {
        let size = (320.0, height as f32);
        let mut rt = opened(&fake, size, 90);
        // The harness takes only its 390 by 844 window for a phone; this one is laid out as on it.
        rt.update(|st, _| st.device.phone = true);
        frames(&mut rt, 5);
        for post in ["acts-90", "acts-91"] {
            // A post whose middle is under the bar or the box cannot be pressed.
            let [_, y, _, h] = rect(&rt, &format!("{post}-row"));
            if y + h / 2.0 < 80.0 || y + h / 2.0 > size.1 - 140.0 {
                continue;
            }
            tried += 1;
            long_press(&mut rt, post);
            let at = format!("{post} in a {height} high window");
            assert!(has(&rt, "post-menu-reactions"), "{at}: {:?}", keys(&rt));
            let [_, pill_y, _, pill_h] = rect(&rt, "post-menu-reactions");
            let [_, menu_y, _, menu_h] = rect(&rt, "post-menu-menu");
            assert!(pill_y >= 0.0 && menu_y >= 0.0, "{at}: off the top");
            assert!(
                pill_y + pill_h <= size.1,
                "{at}: the pill runs off the foot"
            );
            assert!(
                menu_y + menu_h <= size.1,
                "{at}: the menu runs off the foot"
            );
            assert!(
                menu_y + menu_h <= pill_y || menu_y >= pill_y + pill_h,
                "{at}: the menu at {menu_y}..{} covers the pill at {pill_y}..{}",
                menu_y + menu_h,
                pill_y + pill_h
            );
            crate::ui_tests::tap(&mut rt, "menu-react-eyes");
            frames(&mut rt, 2);
        }
    }
    assert!(tried > 20, "only {tried} posts could be pressed");
}

#[test]
fn on_the_iphone_a_tap_outside_closes_the_pill_and_the_menu() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    long_press(&mut rt, "acts-91");
    for k in ["post-menu-reactions", "post-menu-menu", "post-dim-top"] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
    // A tap on the dim left of the post, clear of the pill and the menu.
    let (x, y) = (4.0, PHONE.1 / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    frames(&mut rt, 10);
    for k in ["post-menu-reactions", "post-menu-menu", "post-dim-top"] {
        assert!(!has(&rt, k), "{k} stays open: {:?}", keys(&rt));
    }
    assert!(
        writes(&fake, "/api/posts/91/reactions").is_empty()
            && read(&mut rt, |st| st.acts.picking.is_none()),
        "the tap acted on something"
    );
    // The long press works again after it.
    long_press(&mut rt, "acts-91");
    assert!(has(&rt, "post-menu-reactions"));
}

#[test]
fn copy_text_copy_link_and_share_take_the_post() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 90);
    #[cfg(target_os = "linux")]
    let clip = {
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        clip
    };
    long_press(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "menu-copy");
    frames(&mut rt, 2);
    long_press(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "menu-link");
    frames(&mut rt, 2);
    long_press(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "menu-share");
    frames(&mut rt, 2);
    let (copied, shared) = read(&mut rt, |st| {
        (st.acts.copied.clone(), st.acts.shared.clone())
    });
    assert_eq!(
        copied,
        vec!["About two hours.".to_owned(), "#91".to_owned()]
    );
    let who = crate::ui::home::name("coordinator");
    assert_eq!(
        shared,
        vec![format!("> About two hours.\n\n— {who}, in {who}")]
    );
    #[cfg(target_os = "linux")]
    {
        assert_eq!(
            clip.text().as_deref().map(|s| s.as_str()),
            Some(shared[0].as_str())
        );
        assert_eq!(
            read(&mut rt, |st| st.notice.as_ref().map(|n| n.0.clone())).as_deref(),
            Some("Copied")
        );
    }
}

#[test]
fn forward_picker_label_starts_at_the_list_row_inset() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-forward");
    frames(&mut rt, 2);
    let [x, y, _, h] = rect(&rt, "forward-general");
    let label = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .find(|e| e.text.as_deref() == Some("General") && e.rect[1] >= y && e.rect[1] < y + h)
        .expect("General label in forward row");
    // The row's 16-point inset, the 22-point sign and the 10-point gap, as in the left column.
    assert!(
        (label.rect[0] - (x + 48.0)).abs() < 1.0,
        "label x = {}, row x = {x}; expected the name after the sign",
        label.rect[0]
    );
}

#[test]
fn forward_picker_row_shows_hover_press_and_takes_keyboard_focus() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-forward");
    frames(&mut rt, 2);
    let mut keyboard_focused = false;
    for _ in 0..30 {
        press(&mut rt, Key::Tab);
        if crate::ui_tests::on_screen(&rt)
            .iter()
            .any(|e| e.key.as_deref() == Some("forward-general") && e.focused)
        {
            keyboard_focused = true;
            break;
        }
    }
    assert!(
        keyboard_focused,
        "Tab reaches the first forward destination"
    );

    let [x, y, w, h] = rect(&rt, "forward-general");
    let sample = |rt: &mut Runtime<State>| {
        let (width, _, pixels) = rt
            .capture_subtree_pixels("kit-root")
            .unwrap()
            .to_rgba()
            .unwrap();
        let scale = width as f32 / rect(rt, "kit-root")[2];
        let row = ((y + h / 2.0) * scale) as usize;
        let column = ((x + w - 12.0) * scale) as usize;
        let at = (row * width as usize + column) * 4;
        pixels[at..at + 4].to_vec()
    };
    rt.pointer_move(0.0, 0.0);
    frames(&mut rt, 10);
    let idle = sample(&mut rt);
    hover(&mut rt, "forward-general");
    frames(&mut rt, 10);
    let hovered = sample(&mut rt);
    rt.pointer_down(x + w - 12.0, y + h / 2.0);
    frames(&mut rt, 10);
    let pressed = sample(&mut rt);
    // Headless light-theme colours at a clear point in the row, away from text and the ring.
    for (actual, expected, state) in [
        (idle, [251, 251, 252, 255], "unhovered"),
        (hovered, [238, 238, 239, 255], "hover"),
        (pressed, [227, 227, 227, 255], "pressed"),
    ] {
        assert!(
            actual.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 4),
            "{state} row colour: {actual:?}, expected near {expected:?}"
        );
    }
}

#[test]
fn forward_picker_rows_match_the_sidebar_inset_on_mac_and_iphone() {
    for (size, drawing) in [
        (WIDE, "forward-picker-mac"),
        (PHONE, "forward-picker-phone"),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 90);
        if size == PHONE {
            long_press(&mut rt, "acts-91");
            crate::ui_tests::tap(&mut rt, "menu-forward");
        } else {
            hover(&mut rt, "acts-91");
            crate::ui_tests::tap(&mut rt, "acts-91-forward");
        }
        frames(&mut rt, 2);
        rt.pointer_move(0.0, 0.0);
        frames(&mut rt, 2);
        let elements = crate::ui_tests::on_screen(&rt);
        let [list_x, _, list_w, _] = rect(&rt, "forward-list");
        let destinations: Vec<_> = elements
            .iter()
            .filter(|e| {
                e.key.as_deref().is_some_and(|key| {
                    key == "forward-general"
                        || key.starts_with("forward-c-")
                        || key.starts_with("forward-r-")
                })
            })
            .collect();
        assert!(destinations.len() > 1, "the destination rows");
        for line in destinations {
            let [x, y, w, h] = line.rect;
            assert_eq!((x, w), (list_x, list_w), "the whole list row is the target");
            if size == PHONE {
                assert!(h >= 44.0, "phone rows keep their touch target: {h}");
            }
            // Searched from the list on: the thread behind the panel holds the same names.
            let label = elements
                .iter()
                .skip_while(|e| e.key.as_deref() != Some("forward-list"))
                .find(|e| {
                    e.text == line.accessible_name
                        && e.text.is_some()
                        && e.rect[0] >= x
                        && e.rect[0] < x + w
                        && e.rect[1] >= y
                        && e.rect[1] < y + h
                })
                .expect("destination label in its row");
            assert!(
                (label.rect[0] - x - 48.0).abs() < 1.0,
                "{}",
                label.text.as_deref().unwrap()
            );
        }
        crate::ui_tests::compare(&mut rt, drawing);
        // A press at the far edge, outside the label, still chooses the destination.
        let [x, y, w, h] = rect(&rt, "forward-general");
        rt.pointer_down(x + w - 4.0, y + h / 2.0);
        rt.pointer_up(x + w - 4.0, y + h / 2.0);
        frames(&mut rt, 2);
        assert!(!has(&rt, "forward-picker-dialog"));
        assert!(read(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.draft.text().contains("Forwarded from"))
            })
        }));
    }
}

#[test]
fn forward_opens_a_thread_there_with_the_post_quoted_and_linked_unsent() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-forward");
    frames(&mut rt, 2);
    assert!(has(&rt, "forward-picker-dialog"), "{:?}", keys(&rt));
    crate::ui_tests::tap(&mut rt, "forward-general");
    frames(&mut rt, 4);
    let text = read(&mut rt, |st| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => Some(c.draft.edit.text.clone()),
            _ => None,
        })
    })
    .expect("a channel is open");
    let who = crate::ui::home::name("coordinator");
    assert!(text.starts_with("> About two hours.\n\n"), "{text:?}");
    assert!(
        text.ends_with(&format!(
            "[Forwarded from {who} in {who}]({KEPT}/#inbox/topic/90/post/91)"
        )),
        "{text:?}"
    );
    assert!(
        writes(&fake, "/api/topics").is_empty(),
        "sent: {:?}",
        fake.written()
    );
}

#[test]
fn forward_finds_a_named_role_by_name_or_id_and_the_line_keeps_ids() {
    for search in ["night o", "des"] {
        let fake = Arc::new(Fake::console());
        let mut nav: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        for (role, shown) in [("design", "Night Owl"), ("coordinator", "Lantern")] {
            if nav["roles"][role].is_null() {
                nav["roles"][role] = json!({"mark": {"glyph": "key", "colour": "green"}});
            }
            nav["roles"][role]["name"] = json!(shown);
        }
        fake.serve("/api/nav", nav.to_string());
        let mut rt = opened(&fake, WIDE, 90);
        hover(&mut rt, "acts-91");
        crate::ui_tests::tap(&mut rt, "acts-91-forward");
        frames(&mut rt, 2);
        for c in search.chars() {
            press(&mut rt, Key::Text(c.to_string()));
        }
        frames(&mut rt, 2);
        assert!(has(&rt, "forward-r-design"), "{search}: {:?}", keys(&rt));
        assert!(!has(&rt, "forward-general"), "{search}");
        crate::ui_tests::tap(&mut rt, "forward-r-design");
        frames(&mut rt, 4);
        let text = read(&mut rt, |st| {
            st.screens.iter().rev().find_map(|(_, s)| match s {
                Screen::Channel(c) => Some(c.draft.edit.text.clone()),
                _ => None,
            })
        })
        .expect("a role's page is open");
        assert!(
            text.ends_with(&format!(
                "[Forwarded from Coordinator in Coordinator]({KEPT}/#inbox/topic/90/post/91)"
            )),
            "{text:?}"
        );
    }
}

#[test]
fn add_reaction_opens_a_picker_of_every_emoji_with_a_search_field() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-add");
    frames(&mut rt, 2);
    assert!(
        has(&rt, "emoji-search") && has(&rt, "emoji-rocket"),
        "{:?}",
        keys(&rt)
    );
    rt.update(|st, _| st.acts.search.text = "rock".into());
    frames(&mut rt, 2);
    assert!(has(&rt, "emoji-rocket") && !has(&rt, "emoji-eyes"));
    crate::ui_tests::tap(&mut rt, "emoji-rocket");
    let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
    assert_eq!(sent, vec![(Method::Json, json!({"emoji": "🚀"}))]);
}

#[test]
fn the_picker_offers_every_emoji_a_cat_a_flag_and_a_skin_tone() {
    for (search, key, emoji) in [
        ("cat", "emoji-cat", "🐈"),
        ("united states", "emoji-flag: United States", "🇺🇸"),
        ("thumbs up light", "emoji-thumbs up: light skin tone", "👍🏻"),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 90);
        hover(&mut rt, "acts-91");
        crate::ui_tests::tap(&mut rt, "acts-91-add");
        frames(&mut rt, 2);
        rt.update(|st, _| st.acts.search.text = search.into());
        frames(&mut rt, 2);
        assert!(has(&rt, key), "no {key} for {search:?}");
        crate::ui_tests::tap(&mut rt, key);
        let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
        assert_eq!(sent, vec![(Method::Json, json!({"emoji": emoji}))]);
    }
}

#[test]
fn on_a_channel_entry_chips_draw_and_reply_opens_the_thread_with_its_box_in_focus() {
    let fake = Arc::new(Fake::console());
    let mut rt = general(&fake, WIDE);
    assert_eq!(
        name(&rt, "acts-entry-75-chip-0").as_deref(),
        Some("+1 1, you reacted")
    );
    crate::ui_tests::tap(&mut rt, "acts-entry-75-chip-0");
    let sent = wrote(&mut rt, &fake, "/api/posts/75/reactions");
    assert_eq!(sent, vec![(Method::Delete, json!({"emoji": "+1"}))]);
    hover(&mut rt, "acts-entry-75");
    assert!(has(&rt, "acts-entry-75-bar"));
    crate::ui_tests::tap(&mut rt, "acts-entry-75-reply");
    for _ in 0..600 {
        if has(&rt, "reply") {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    frames(&mut rt, 2);
    assert!(read(&mut rt, |st| thread(st).is_some_and(|t| t.id == 75)));
    assert_eq!(focused(&rt).as_deref(), Some("reply"));
}

#[test]
fn on_the_iphone_a_swipe_right_on_an_entry_opens_its_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = general(&fake, PHONE);
    // The list opens at its foot; bring this entry's top inside the viewport before swiping.
    rt.wheel(195.0, 400.0, 100.0);
    frames(&mut rt, 3);
    let entry = rect(&rt, "acts-entry-75");
    let view = rect(&rt, "channel-list");
    assert!(
        entry[1] + (entry[3] / 2.0).min(20.0) >= view[1],
        "entry {entry:?}, view {view:?}"
    );
    swipe_right(&mut rt, "acts-entry-75", 60.0);
    for _ in 0..600 {
        if has(&rt, "reply") {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(read(&mut rt, |st| thread(st).is_some_and(|t| t.id == 75)));
}

#[test]
fn rows_in_lists_have_no_swipe_and_a_long_press_opens_the_threads_menu() {
    let mut rt = home_ready(PHONE);
    // Inbox's rows are the list (t-786: Home's left column holds Inbox on top).
    inbox(&mut rt);
    assert!(!keys(&rt).iter().any(|k| k.starts_with("acts-")));
    long_press(&mut rt, "unread-2");
    for k in ["thread-rename", "thread-move", "thread-unsubscribe"] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
}

/// The first and last bytes of a long post's text, to select a line at its top or its foot.
fn long() -> String {
    "word ".repeat(300)
}

/// Selects a few words in the middle of post `id`'s text with the pointer.
fn drag_in_the_middle(rt: &mut Runtime<State>, id: u64) {
    let [x, y, _, h] = rect(rt, &format!("body-{id}"));
    let y = (y + h / 2.0).clamp(150.0, 400.0);
    rt.pointer_move(x + 4.0, y);
    rt.pointer_down(x + 4.0, y);
    for i in 1..=8 {
        rt.pointer_move(x + 4.0 + 12.0 * i as f32, y);
        rt.frame(1.0 / 60.0);
    }
    rt.pointer_up(x + 100.0, y);
    frames(rt, 3);
}

#[test]
fn quote_sits_beside_the_selection_not_the_post() {
    let text = long();
    // On the Mac above the selection: from the middle of a long post it is far below its top.
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root", &text);
    let mut rt = opened(&fake, WIDE, 700);
    drag_in_the_middle(&mut rt, 702);
    let (body, quote) = (rect(&rt, "body-702"), rect(&rt, "quote-702"));
    assert!(quote[1] > body[1] + 60.0, "quote {quote:?} body {body:?}");
    assert!(
        quote[1] + quote[3] <= body[1] + body[3],
        "quote {quote:?} body {body:?}"
    );
    // On the iPhone just below it: from the middle it is far above the post's foot.
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root", &text);
    let mut rt = opened(&fake, PHONE, 700);
    drag_in_the_middle(&mut rt, 702);
    let (body, quote) = (rect(&rt, "body-702"), rect(&rt, "quote-702"));
    assert!(quote[1] >= body[1], "quote {quote:?} body {body:?}");
    assert!(
        quote[1] + 60.0 < body[1] + body[3],
        "quote {quote:?} body {body:?}"
    );
}

#[test]
fn the_floating_quote_is_opaque_and_its_hint_stays_off_the_selection() {
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root", &long());
    let mut rt = opened(&fake, WIDE, 700);
    drag_in_the_middle(&mut rt, 702);
    let fill = crate::ui_tests::on_screen(&rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("quote-702"))
        .and_then(|e| e.effective_fill);
    let quote = rect(&rt, "quote-702");
    // The selection starts just under the button.
    let selection = quote[1] + quote[3] + QUOTE_GAP;
    let hint = tooltip(&mut rt, "quote-702");
    let tip = rt.help_tooltip().map(|(_, r)| r);
    assert!(
        fill.is_some_and(|c| c.a == 1.0) && tip.is_none_or(|r| r[1] + r[3] <= selection),
        "fill {fill:?}; hint {hint:?} at {tip:?}, the selection starts at {selection}"
    );
}

/// The fill of the floating Quote once it has settled, with a check that the window paints it
/// solid: an element's opacity is not in its fill, so the pixels left of the label, where the
/// post's text runs behind, must all be that fill.
fn quote_fill(rt: &mut Runtime<State>) -> Color {
    frames(rt, 60);
    let fill = crate::ui_tests::on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some("quote-702"))
        .and_then(|e| e.effective_fill)
        .expect("Quote has a fill");
    let want = [1, 3, 5].map(|i| u8::from_str_radix(&fill.hex()[i..i + 2], 16).unwrap());
    let [x, y, _, h] = rect(rt, "quote-702");
    let screen = rect(rt, "kit-root");
    let (w, _, rgba) = rt
        .capture_subtree_pixels("kit-root")
        .expect("the screen renders with no window")
        .to_rgba()
        .expect("the render has pixels");
    let scale = w as f32 / screen[2];
    let px = |v: f32| (v * scale) as u32;
    for row in px(y - screen[1] + 6.0)..px(y - screen[1] + h - 6.0) {
        for col in px(x - screen[0] + 3.0)..px(x - screen[0] + 9.0) {
            let i = ((row * w + col) * 4) as usize;
            let got = [rgba[i], rgba[i + 1], rgba[i + 2]];
            assert!(
                got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 2),
                "Quote is painted {got:?} at ({col}, {row}), its fill is {want:?}"
            );
        }
    }
    fill
}

#[test]
fn the_floating_quote_is_opaque_at_rest_hovered_and_pressed_in_light_and_dark() {
    let mut rests = Vec::new();
    for (size, dark) in [(WIDE, false), (WIDE, true), (PHONE, false), (PHONE, true)] {
        let fake = Arc::new(Fake::console());
        ordinary(&fake, 700, "Root", &long());
        let mut rt = opened(&fake, size, 700);
        rt.set_system_dark(dark);
        frames(&mut rt, 2);
        drag_in_the_middle(&mut rt, 702);
        let [x, y, w, h] = rect(&rt, "quote-702");
        let (body, quote) = (rect(&rt, "body-702"), [x, y, w, h]);
        assert!(
            quote[1] > body[1] && quote[1] + quote[3] < body[1] + body[3],
            "Quote {quote:?} is not over the text {body:?}"
        );
        // The pointer is still where the drag ended, off the button.
        let rest = quote_fill(&mut rt);
        hover(&mut rt, "quote-702");
        let hovered = quote_fill(&mut rt);
        rt.pointer_down(x + w / 2.0, y + h / 2.0);
        let pressed = quote_fill(&mut rt);
        for (state, fill) in [("rest", rest), ("hovered", hovered), ("pressed", pressed)] {
            assert_eq!(fill.a, 1.0, "{size:?} dark={dark} {state}: {fill:?}");
        }
        assert_ne!(hovered, rest, "{size:?} dark={dark}: no hover tint");
        assert_ne!(pressed, rest, "{size:?} dark={dark}: no press tint");
        rests.push(rest);
    }
    assert_ne!(rests[0], rests[1], "the dark theme was not drawn");
    assert_ne!(rests[2], rests[3], "the dark theme was not drawn");
}

#[test]
fn hovering_the_floating_quote_draws_nothing_over_the_selected_line() {
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root", &long());
    let mut rt = opened(&fake, WIDE, 700);
    drag_in_the_middle(&mut rt, 702);
    hover(&mut rt, "quote-702");
    rt.frame(rt.help_delay);
    frames(&mut rt, 60);
    // The one selected line starts where `quote_float` places Quote above, and runs the width
    // of the body.
    let [x, _, w, _] = rect(&rt, "body-702");
    let top = rect(&rt, "quote-702")[1] + QUOTE_H + QUOTE_GAP;
    let foot = top + 20.0;
    let over_line: Vec<[f32; 4]> = rt
        .drawn_above("body-702")
        .into_iter()
        .map(|o| o.rect)
        .filter(|[ox, oy, ow, oh]| *ox < x + w && ox + ow > x && *oy < foot && oy + oh > top)
        .collect();
    assert!(over_line.is_empty(), "drawn over the line: {over_line:?}");
    assert_eq!(name(&rt, "quote-702").as_deref(), Some("Quote"));
    let described = rt.accessibility_tree().nodes.iter().any(|(_, n)| {
        n.label() == Some("Quote") && n.description() == Some("Quote the selection in the reply")
    });
    assert!(described, "Quote has no description");
}

#[test]
fn the_floating_quote_is_drawn_over_a_paragraph() {
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root", &"word ".repeat(150));
    let mut rt = opened(&fake, WIDE, 700);
    drag_in_the_middle(&mut rt, 702);
    let (body, quote) = (rect(&rt, "body-702"), rect(&rt, "quote-702"));
    assert!(quote[1] > body[1], "Quote {quote:?} is not over {body:?}");
    crate::ui_tests::compare(&mut rt, "quote-over-text");
}

#[test]
fn an_ordinary_threads_root_has_no_reply_in_its_swipe_bar_or_menu() {
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root", "Answer");
    let mut rt = opened(&fake, WIDE, 700);
    // The root's row has no swipe tray, and a right click still opens its menu.
    assert!(!has(&rt, "acts-701-leading-tray"), "{:?}", keys(&rt));
    assert!(has(&rt, "acts-702-leading-tray"), "{:?}", keys(&rt));
    let [x, y, w, h] = rect(&rt, "acts-701");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(
        has(&rt, "menu-copy") && !has(&rt, "menu-reply"),
        "{:?}",
        keys(&rt)
    );
    press(&mut rt, Key::Escape);
    frames(&mut rt, 2);
    hover(&mut rt, "acts-701");
    assert!(has(&rt, "acts-701-bar"), "{:?}", keys(&rt));
    assert!(!has(&rt, "acts-701-reply"), "{:?}", keys(&rt));
    crate::ui_tests::tap(&mut rt, "acts-701-more");
    frames(&mut rt, 2);
    assert!(
        has(&rt, "menu-copy") && !has(&rt, "menu-reply"),
        "{:?}",
        keys(&rt)
    );
    press(&mut rt, Key::Escape);
    frames(&mut rt, 2);
    // Its reply keeps Reply.
    hover(&mut rt, "acts-702");
    assert!(has(&rt, "acts-702-reply"));
    // The swipe on the root does nothing; on the phone too.
    let mut rt = opened(&fake, PHONE, 700);
    swipe_right(&mut rt, "acts-701", 60.0);
    assert_eq!(quoting(&mut rt), None);
    swipe_right(&mut rt, "acts-702", 60.0);
    assert_eq!(quoting(&mut rt), Some(702));
    long_press(&mut rt, "acts-701");
    assert!(
        has(&rt, "menu-copy") && !has(&rt, "menu-reply"),
        "{:?}",
        keys(&rt)
    );
}

#[test]
fn a_direct_threads_first_message_keeps_reply_and_answers_it() {
    let fake = Arc::new(Fake::console());
    // The working line can push the first message above the viewport in a bottom-anchored
    // thread. Bring it into view before using its hover actions; Reply must still answer it.
    let mut rt = opened(&fake, WIDE, 90);
    // The list sticks to the bottom on open; a user scrolls up to the first message first.
    let [x, y, w, h] = rect(&rt, "thread-posts");
    rt.wheel(x + w / 2.0, y + h / 2.0, 100_000.0);
    frames(&mut rt, 30);
    rt.update(|_, tx| tx.scroll_into_view("acts-90-row"));
    frames(&mut rt, 3);
    hover(&mut rt, "acts-90");
    assert!(has(&rt, "acts-90-reply"), "{:?}", keys(&rt));
    // A press as a user makes it, with no settle first: `tap` settles, and a settle pins a
    // stick-to-bottom list back to its foot, which a user's scroll-up never does.
    let reply = crate::ui_tests::element(&rt, "acts-90-reply").expect("acts-90-reply is on screen");
    let [rx, ry, rw, rh] = reply.visible;
    assert!(
        rw > 0.0 && rh > 0.0,
        "acts-90-reply is clipped away: {:?}",
        reply.rect
    );
    let (cx, cy) = (rx + rw / 2.0, ry + rh / 2.0);
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    frames(&mut rt, 2);
    assert_eq!(quoting(&mut rt), Some(90));
    let mut rt = opened(&fake, PHONE, 90);
    swipe_right(&mut rt, "acts-90", 60.0);
    assert_eq!(quoting(&mut rt), Some(90));
}

#[test]
fn quote_on_a_roots_text_makes_the_reply_answer_the_root() {
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root words", "Answer");
    let mut rt = opened(&fake, WIDE, 700);
    rt.update(|_, tx| tx.select_all_text("body-701"));
    frames(&mut rt, 3);
    crate::ui_tests::tap(&mut rt, "quote-701");
    frames(&mut rt, 2);
    assert_eq!(draft(&mut rt), "> Root words\n\n");
    assert_eq!(quoting(&mut rt), Some(701));
    for c in "Yes".chars() {
        press(&mut rt, Key::Text(c.to_string()));
    }
    press(&mut rt, Key::Enter);
    let sent = wrote(&mut rt, &fake, "/api/topics/700/reply");
    assert_eq!(sent[0].1["reply_to"], json!(701), "{sent:?}");
}

#[test]
fn share_sends_the_whole_post_however_long() {
    let text = format!("{}END", "word ".repeat(1000));
    let fake = Arc::new(Fake::console());
    ordinary(&fake, 700, "Root", &text);
    let mut rt = opened(&fake, PHONE, 700);
    long_press(&mut rt, "acts-702");
    crate::ui_tests::tap(&mut rt, "menu-share");
    frames(&mut rt, 2);
    let shared = read(&mut rt, |st| st.acts.shared.clone());
    assert_eq!(shared.len(), 1);
    assert!(
        shared[0].len() > 5000 && !shared[0].contains('…'),
        "{}",
        shared[0].len()
    );
    assert!(
        shared[0].contains("wordEND")
            || shared[0].contains("word END")
            || shared[0].contains("END")
    );
    assert!(
        shared[0].ends_with(&format!("— {}, in Code", crate::ui::home::name("design")))
            || shared[0].contains("\n\n— ")
    );
}

/// An entry whose root the topics read cut: `root_more` is set and the thread has all of it.
fn cut_entry(fake: &Arc<Fake>, size: (f32, f32), whole: &str) -> Runtime<State> {
    fake.serve(
        "/api/topics/75",
        json!({"id": 75, "title": "Long", "state": "open",
        "members": ["design", "owner", "coordinator"],
        "posts": [{"id": 75, "at": 1_796_209_800_000_i64, "sender": "owner", "kind": "note",
                   "text": whole}]})
        .to_string(),
    );
    let head = whole[..600].to_owned();
    general_with(fake, size, move |t| {
        t["root_text"] = json!(head);
        t["root_more"] = json!(true);
    })
}

/// A window tall enough to show the tall entry whole: a channel that scrolls opens at its foot,
/// and the entry's top, where its bar shows, would be above it.
const TALL: (f32, f32) = (1200.0, 1400.0);

#[test]
fn copy_text_and_share_on_a_cut_entry_take_the_whole_post() {
    let whole = format!("{}THE END", "mid ".repeat(300));
    let fake = Arc::new(Fake::console());
    let mut rt = cut_entry(&fake, TALL, &whole);
    for (more, item) in [
        ("acts-entry-75-more", "menu-copy"),
        ("acts-entry-75-more", "menu-share"),
    ] {
        hover(&mut rt, "acts-entry-75");
        crate::ui_tests::tap(&mut rt, more);
        frames(&mut rt, 2);
        crate::ui_tests::tap(&mut rt, item);
        for _ in 0..600 {
            let n = read(&mut rt, |st| st.acts.copied.len() + st.acts.shared.len());
            if n > 0 && item == "menu-copy" || n > 1 {
                break;
            }
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }
    let (copied, shared) = read(&mut rt, |st| {
        (st.acts.copied.clone(), st.acts.shared.clone())
    });
    assert_eq!(copied, vec![whole.clone()]);
    assert!(shared[0].contains("THE END"), "{}", shared[0]);
}

#[test]
fn copy_text_on_a_stand_ups_cut_entry_takes_its_summary_not_its_root() {
    let whole = format!("{}THE END", "mid ".repeat(300));
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/topics/75",
        json!({"id": 75, "title": "Stand-up", "state": "open", "members": ["flywheel", "owner"],
        "standup": {"summary": {"id": 76, "unread": true}, "folded": 1},
        "posts": [
            {"id": 75, "at": 1, "sender": "yardd", "kind": "post", "text": "The reports", "folded": true},
            {"id": 76, "at": 2, "sender": "flywheel", "kind": "reply", "text": whole},
            // One role to another after it, the same as far as the list cuts.
            {"id": 77, "at": 3, "sender": "design", "kind": "reply", "text": format!("{}ANOTHER END", "mid ".repeat(300))},
        ]})
        .to_string(),
    );
    let head = whole[..600].to_owned();
    let mut rt = general_with(&fake, TALL, move |t| {
        t["root_text"] = json!(head);
        t["root_more"] = json!(true);
        t["standup"] = json!({"post": 76});
    });
    hover(&mut rt, "acts-entry-75");
    crate::ui_tests::tap(&mut rt, "acts-entry-75-more");
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "menu-copy");
    until(&mut rt, |st| !st.acts.copied.is_empty());
    assert_eq!(
        read(&mut rt, |st| st.acts.copied.clone()),
        vec![whole.clone()]
    );
}

#[test]
fn share_and_forward_on_a_stand_ups_entry_name_who_wrote_its_text() {
    let fake = Arc::new(Fake::console());
    let mut rt = general_with(&fake, TALL, |t| {
        t["root_text"] = json!("All is well.");
        t["root_more"] = json!(false);
        t["standup"] = json!({"post": 76, "post_sender": "flywheel", "post_at": 2});
    });
    let name = crate::ui::home::name("flywheel");
    hover(&mut rt, "acts-entry-75");
    crate::ui_tests::tap(&mut rt, "acts-entry-75-more");
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "menu-share");
    until(&mut rt, |st| !st.acts.shared.is_empty());
    let shared = read(&mut rt, |st| st.acts.shared[0].clone());
    assert!(shared.contains(&format!("— {name}, in")), "{shared}");
    hover(&mut rt, "acts-entry-75");
    crate::ui_tests::tap(&mut rt, "acts-entry-75-forward");
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "forward-general");
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if c.draft.edit.text.contains("Forwarded from Flywheel in"))
        })
    });
}

#[test]
fn forward_of_a_cut_entry_quotes_the_whole_post() {
    let whole = format!("{}THE END", "mid ".repeat(300));
    let fake = Arc::new(Fake::console());
    let mut rt = cut_entry(&fake, TALL, &whole);
    hover(&mut rt, "acts-entry-75");
    crate::ui_tests::tap(&mut rt, "acts-entry-75-forward");
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "forward-general");
    let mut text = String::new();
    for _ in 0..600 {
        text = read(&mut rt, |st| {
            st.screens
                .iter()
                .find_map(|(_, s)| match s {
                    Screen::Channel(c) => Some(c.draft.edit.text.clone()),
                    _ => None,
                })
                .unwrap_or_default()
        });
        if text.contains("THE END") {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(text.contains("THE END"), "{text:?}");
}

#[test]
fn two_quick_taps_on_a_reaction_write_in_order_one_at_a_time() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    fake.hold_writes();
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-react-thumbs up");
    frames(&mut rt, 2);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-react-thumbs up");
    frames(&mut rt, 2);
    for _ in 0..50 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    // The second tap waits for the first write to land.
    assert_eq!(
        writes(&fake, "/api/posts/91/reactions").len(),
        1,
        "{:?}",
        fake.written()
    );
    fake.release_writes();
    for _ in 0..600 {
        if writes(&fake, "/api/posts/91/reactions").len() == 2 {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    let sent = writes(&fake, "/api/posts/91/reactions");
    assert_eq!(
        sent,
        vec![
            (Method::Json, json!({"emoji": "👍"})),
            (Method::Delete, json!({"emoji": "👍"}))
        ]
    );
}

#[test]
fn plus_one_and_eyes_each_react_in_one_press() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-react-+1");
    let sent = wrote(&mut rt, &fake, "/api/posts/91/reactions");
    assert_eq!(sent, vec![(Method::Json, json!({"emoji": "+1"}))]);
    frames(&mut rt, 4);
    hover(&mut rt, "acts-91");
    crate::ui_tests::tap(&mut rt, "acts-91-react-eyes");
    for _ in 0..600 {
        if writes(&fake, "/api/posts/91/reactions").len() == 2 {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(
        writes(&fake, "/api/posts/91/reactions")[1],
        (Method::Json, json!({"emoji": "👀"}))
    );
}

#[test]
fn on_the_mac_a_right_click_on_a_list_row_opens_the_threads_menu() {
    let mut rt = home_ready(WIDE);
    inbox(&mut rt);
    let [x, y, w, h] = rect(&rt, "unread-2");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    for k in ["thread-rename", "thread-move", "thread-unsubscribe"] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
}

#[test]
fn on_the_mac_a_right_click_on_an_unread_row_opens_the_threads_menu() {
    let mut rt = home_ready(WIDE);
    unread_filter(&mut rt);
    let [x, y, w, h] = rect(&rt, "unread-50");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "thread-move"), "no menu: {:?}", keys(&rt));
}

/// The Inbox at `size`, with the Unread entries and the Needs you topics served in place of the
/// fixtures, each a JSON list.
fn inbox_served(size: (f32, f32), unread: &str, topics: &str) -> Runtime<State> {
    inbox_served_with(size, unread, topics).0
}

/// As [`inbox_served`], and the fake, for the writes a test makes.
fn inbox_served_with(size: (f32, f32), unread: &str, topics: &str) -> (Runtime<State>, Arc<Fake>) {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/inbox",
        format!(r#"{{"needs": [], "unread": {unread}}}"#),
    );
    fake.serve(
        "/api/needs-you",
        format!(r#"{{"alerts": [], "recorded_answers": [], "topics": {topics}}}"#),
    );
    let mut rt = crate::ui_tests::runtime(&fake, crate::ui_tests::kept(KEPT), size);
    rt.update(|st, _| crate::ui::home::refresh(st));
    until(&mut rt, crate::ui_tests::home_and_beside_settled(size.0));
    unread_filter(&mut rt);
    frames(&mut rt, 60);
    (rt, fake)
}

/// An Unread entry: a channel thread (`role` empty), a role's Direct conversation (`thread`
/// null) or a thread inside one (`thread` its id and title).
fn unread_entry(id: u64, role: &str, thread: &str) -> String {
    let (place, direct_role) = match role {
        "" => ("#console", "null".to_owned()),
        r => ("Direct", format!("\"{r}\"")),
    };
    format!(
        r#"{{"id": {id}, "kind": "thread", "title": "Row {id}", "place": "{place}",
        "work": null, "last_at": 1796219000000, "root_text": "A root.",
        "last": {{"by": "surveyor", "line": "A line."}},
        "direct_role": {direct_role}, "direct_thread": {thread}}}"#
    )
}

/// A Needs you topic: a channel thread (`role` empty), a role's Direct conversation or a thread
/// inside one, as [`unread_entry`].
fn owed_entry(id: u64, role: &str, thread: &str) -> String {
    let (place, direct_role) = match role {
        "" => ("#console", "null".to_owned()),
        r => ("Direct", format!("\"{r}\"")),
    };
    format!(
        r#"{{"id": {id}, "title": "Owed {id}", "asked_by": "surveyor", "last_at": 1796219000000,
        "work": null, "place": "{place}", "kind": "question", "direct_role": {direct_role},
        "direct_thread": {thread}}}"#
    )
}

/// Waits until the open row menu's own read of its thread has landed: its follow row, which is
/// disabled until then, is `key` and takes a press.
fn follow_read(rt: &mut Runtime<State>, key: &str) {
    for _ in 0..2_000 {
        if crate::ui_tests::element(rt, key).is_some_and(|e| !e.disabled) {
            return;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    panic!("no enabled {key}: {:?}", keys(rt));
}

const THREAD_IN_DIRECT: &str = r#"{"id": 420, "title": "A thread in Direct"}"#;

#[test]
fn on_the_mac_a_right_click_on_an_unread_channel_row_opens_its_full_menu() {
    let unread = format!("[{}]", unread_entry(40, "", "null"));
    let mut rt = inbox_served(WIDE, &unread, "[]");
    let [x, y, w, h] = rect(&rt, "unread-40");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    follow_read(&mut rt, "thread-unsubscribe");
    for k in ["thread-rename", "thread-move", "thread-unsubscribe"] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
    crate::ui_tests::compare(&mut rt, "inbox-unread-menu");
}

#[test]
fn on_the_mac_a_right_click_on_an_unread_conversation_row_opens_no_menu() {
    let unread = format!("[{}]", unread_entry(41, "design", "null"));
    let mut rt = inbox_served(WIDE, &unread, "[]");
    let [x, y, w, h] = rect(&rt, "unread-41");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(
        !has(&rt, "thread-move"),
        "a conversation's row opened a menu: {:?}",
        keys(&rt)
    );
}

#[test]
fn on_the_mac_a_right_click_on_an_unread_thread_inside_a_conversation_offers_move_alone() {
    let unread = format!("[{}]", unread_entry(42, "design", THREAD_IN_DIRECT));
    let mut rt = inbox_served(WIDE, &unread, "[]");
    let [x, y, w, h] = rect(&rt, "unread-42");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "thread-move"), "no menu: {:?}", keys(&rt));
    assert!(!has(&rt, "thread-rename"), "{:?}", keys(&rt));
    assert!(!has(&rt, "thread-unsubscribe"), "{:?}", keys(&rt));
}

#[test]
fn on_the_iphone_a_long_press_on_an_unread_row_opens_the_threads_sheet() {
    let unread = format!("[{}]", unread_entry(40, "", "null"));
    let mut rt = inbox_served(PHONE, &unread, "[]");
    long_press(&mut rt, "unread-40");
    frames(&mut rt, 2);
    for k in ["thread-rename", "thread-move"] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
}

#[test]
fn on_the_iphone_a_long_press_on_an_unread_thread_inside_a_conversation_offers_move_alone() {
    let unread = format!("[{}]", unread_entry(42, "design", THREAD_IN_DIRECT));
    let mut rt = inbox_served(PHONE, &unread, "[]");
    long_press(&mut rt, "unread-42");
    frames(&mut rt, 2);
    assert!(has(&rt, "thread-move"), "no menu: {:?}", keys(&rt));
    assert!(
        !has(&rt, "thread-rename") && !has(&rt, "thread-unsubscribe"),
        "{:?}",
        keys(&rt)
    );
}

#[test]
fn on_the_iphone_a_long_press_on_an_unread_conversation_row_opens_no_menu() {
    let unread = format!("[{}]", unread_entry(41, "design", "null"));
    let mut rt = inbox_served(PHONE, &unread, "[]");
    long_press(&mut rt, "unread-41");
    frames(&mut rt, 2);
    assert!(
        !has(&rt, "thread-move") && !has(&rt, "thread-actions-sheet"),
        "a conversation's row opened a menu: {:?}",
        keys(&rt)
    );
}

#[test]
fn move_from_an_unread_thread_inside_a_conversation_places_that_thread_not_the_conversation() {
    let unread = format!("[{}]", unread_entry(42, "design", THREAD_IN_DIRECT));
    let (mut rt, fake) = inbox_served_with(WIDE, &unread, "[]");
    let [x, y, w, h] = rect(&rt, "unread-42");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "thread-move");
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "thread-move-0");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/topics/420/place"),
        vec![(Method::Json, json!({"general": true}))],
    );
}

#[test]
fn a_read_elsewhere_while_the_menu_is_open_keeps_it_on_that_thread() {
    let unread = format!("[{}]", unread_entry(42, "design", THREAD_IN_DIRECT));
    let (mut rt, fake) = inbox_served_with(WIDE, &unread, "[]");
    let [x, y, w, h] = rect(&rt, "unread-42");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "thread-move"), "no menu: {:?}", keys(&rt));
    // The thread is read elsewhere: the Unread entry leaves the Inbox while its menu is open.
    fake.serve("/api/inbox", r#"{"needs": [], "unread": []}"#);
    rt.update(|st, _| crate::ui::home::refresh(st));
    frames(&mut rt, 120);
    assert!(!has(&rt, "unread-42"), "the row stayed: {:?}", keys(&rt));
    assert!(has(&rt, "thread-move"), "the menu closed: {:?}", keys(&rt));
    crate::ui_tests::tap(&mut rt, "thread-move");
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "thread-move-0");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/topics/420/place"),
        vec![(Method::Json, json!({"general": true}))],
    );
}

/// A Needs you row for `key` in a fresh Inbox with `topics`, right clicked; returns the runtime.
fn needs_you_right_click(topics: &str, key: &str) -> Runtime<State> {
    let mut rt = inbox_served(WIDE, "[]", topics);
    inbox(&mut rt);
    frames(&mut rt, 60);
    let [x, y, w, h] = rect(&rt, key);
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    rt
}

#[test]
fn on_the_mac_a_right_click_on_a_needs_you_channel_row_opens_its_full_menu() {
    let mut rt = needs_you_right_click(&format!("[{}]", owed_entry(50, "", "null")), "unread-50");
    // The owner does not follow thread 50, so its follow row is Subscribe.
    follow_read(&mut rt, "thread-subscribe");
    for k in ["thread-rename", "thread-move"] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
}

#[test]
fn on_the_mac_a_right_click_on_a_needs_you_conversation_row_opens_no_menu() {
    let rt = needs_you_right_click(
        &format!("[{}]", owed_entry(51, "design", "null")),
        "unread-51",
    );
    assert!(
        !has(&rt, "thread-move"),
        "a conversation's row opened a menu: {:?}",
        keys(&rt)
    );
}

#[test]
fn on_the_mac_a_right_click_on_a_needs_you_thread_inside_a_conversation_offers_move_alone() {
    let topic = owed_entry(52, "design", THREAD_IN_DIRECT);
    let rt = needs_you_right_click(&format!("[{topic}]"), "unread-52");
    assert!(has(&rt, "thread-move"), "no menu: {:?}", keys(&rt));
    assert!(
        !has(&rt, "thread-rename") && !has(&rt, "thread-unsubscribe"),
        "{:?}",
        keys(&rt)
    );
}

/// A Needs you row for `key` in a fresh iPhone Inbox with `topics`, long pressed; returns the
/// runtime.
fn needs_you_long_press(topics: &str, key: &str) -> Runtime<State> {
    let mut rt = inbox_served(PHONE, "[]", topics);
    inbox(&mut rt);
    frames(&mut rt, 60);
    long_press(&mut rt, key);
    frames(&mut rt, 2);
    rt
}

#[test]
fn on_the_iphone_a_long_press_on_a_needs_you_channel_row_opens_its_full_menu() {
    let mut rt = needs_you_long_press(&format!("[{}]", owed_entry(50, "", "null")), "unread-50");
    // The owner does not follow thread 50, so its follow row is Subscribe.
    follow_read(&mut rt, "thread-subscribe");
    for k in ["thread-rename", "thread-move"] {
        assert!(has(&rt, k), "no {k}: {:?}", keys(&rt));
    }
}

#[test]
fn on_the_iphone_a_long_press_on_a_needs_you_conversation_row_opens_no_menu() {
    let rt = needs_you_long_press(
        &format!("[{}]", owed_entry(51, "design", "null")),
        "unread-51",
    );
    assert!(
        !has(&rt, "thread-move") && !has(&rt, "thread-actions-sheet"),
        "a conversation's row opened a menu: {:?}",
        keys(&rt)
    );
}

#[test]
fn on_the_iphone_a_long_press_on_a_needs_you_thread_inside_a_conversation_offers_move_alone() {
    let topic = owed_entry(52, "design", THREAD_IN_DIRECT);
    let (mut rt, fake) = inbox_served_with(PHONE, "[]", &format!("[{topic}]"));
    inbox(&mut rt);
    frames(&mut rt, 60);
    long_press(&mut rt, "unread-52");
    frames(&mut rt, 2);
    assert!(has(&rt, "thread-move"), "no menu: {:?}", keys(&rt));
    for k in ["thread-rename", "thread-subscribe", "thread-unsubscribe"] {
        assert!(!has(&rt, k), "{k}: {:?}", keys(&rt));
    }
    // The menu acts on the thread inside, not on the conversation.
    crate::ui_tests::tap(&mut rt, "thread-move");
    frames(&mut rt, 2);
    crate::ui_tests::tap(&mut rt, "thread-move-0");
    assert_eq!(
        wrote(&mut rt, &fake, "/api/topics/420/place"),
        vec![(Method::Json, json!({"general": true}))],
    );
}

#[test]
fn on_the_mac_a_right_click_on_a_post_offers_forward_and_opens_the_picker() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0 - 9.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0 - 9.0);
    frames(&mut rt, 2);
    assert!(has(&rt, "menu-forward"), "no Forward: {:?}", keys(&rt));
    let drawing = crate::ui_tests::drawing(&mut rt);
    let working = drawing
        .lines()
        .find(|line| line.starts_with("thread-working "))
        .unwrap();
    assert!(working.ends_with("ink=#606060"), "{working}");
    press(&mut rt, Key::Escape);
    frames(&mut rt, 2);
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    frames(&mut rt, 2);
    crate::ui_tests::compare(&mut rt, "mac-post-menu");
    crate::ui_tests::tap(&mut rt, "menu-forward");
    frames(&mut rt, 2);
    assert!(has(&rt, "forward-list"), "no picker: {:?}", keys(&rt));
    // The picker is for post 91: the destination's draft quotes and links that post.
    crate::ui_tests::tap(&mut rt, "forward-general");
    frames(&mut rt, 4);
    let text = read(&mut rt, |st| {
        st.screens.iter().find_map(|(_, s)| match s {
            Screen::Channel(c) => Some(c.draft.edit.text.clone()),
            _ => None,
        })
    })
    .expect("a channel is open");
    assert!(
        text.ends_with("/#inbox/topic/90/post/91)"),
        "the picker forwarded another post: {text:?}"
    );
}

#[test]
fn put_on_shelf_on_a_cut_entry_offers_a_link_past_the_cut() {
    let whole = format!(
        "{}see https://example.test/after-the-cut",
        "mid ".repeat(300)
    );
    let fake = Arc::new(Fake::console());
    let mut rt = cut_entry(&fake, TALL, &whole);
    hover(&mut rt, "acts-entry-75");
    rt.click("acts-entry-75-more");
    frames(&mut rt, 2);
    assert!(
        has(&rt, "menu-shelf"),
        "a cut root may hold a link past the cut"
    );
    rt.click("menu-shelf");
    for _ in 0..600 {
        if has(&rt, "shelf-to-general") {
            break;
        }
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(
        has(&rt, "shelf-to-general"),
        "the whole post was read and its link is asked for"
    );
}

/// Thread 90 with the owner's "+1" on its root, as the fixture has it, and another role's "🎉"
/// only on its reply: drawn at the phone's and the Mac's size, light and dark, as the kept drawings
/// `reactions-{phone,mac}-{light,dark}`. Both posts' chips stay whole on the screen in each.
#[test]
fn a_post_with_the_owners_reaction_and_one_with_anothers_are_drawn_at_each_size_and_mode() {
    let body = crate::fixtures::thread::serve("/api/topics/90").expect("thread 90 is served");
    let mut topic: Value = serde_json::from_str(body).expect("the fixture is JSON");
    for p in topic["posts"].as_array_mut().expect("posts") {
        if p["id"] == 91 {
            p["reactions"] = json!([{"emoji": "🎉", "by": ["design"]}]);
        }
    }
    for (size, on) in [(PHONE, "phone"), (MAC, "mac")] {
        for dark in [false, true] {
            let fake = Arc::new(Fake::console());
            fake.serve("/api/topics/90", topic.to_string());
            let mut rt = opened(&fake, size, 90);
            rt.set_system_dark(dark);
            frames(&mut rt, 2);
            let shade = if dark { "dark" } else { "light" };
            for key in ["acts-90-chip-0", "acts-91-chip-0"] {
                let [x, y, w, h] = rect(&rt, key);
                assert!(
                    x >= 0.0 && y >= 0.0 && x + w <= size.0 && y + h <= size.1,
                    "{key} is cut off at {size:?}, {shade}: {x} {y} {w} {h}"
                );
            }
            compare(&mut rt, &format!("reactions-{on}-{shade}"));
        }
    }
}
