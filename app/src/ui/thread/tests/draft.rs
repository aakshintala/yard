//! Telling yardd what was seen, kept drafts, the reply box's size and long posts.

use super::*;

#[test]
fn opening_a_thread_tells_yardd_the_newest_post_seen() {
    let fake = Arc::new(Fake::console());
    let _rt = opened(&fake, PHONE, 10);
    assert_eq!(
        writes(&fake, 10, "seen"),
        [serde_json::json!({"post": 18, "mark": 0})]
    );
}

#[test]
fn a_post_that_arrives_in_the_open_thread_is_told_too_and_one_off_screen_is_not() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/500", long(40));
    let mut rt = opened(&fake, PHONE, 500);
    fake.serve("/api/topics/500", long(41));
    rt.update(|st, _| refresh(st, 500));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert_eq!(
        writes(&fake, 500, "seen"),
        [
            serde_json::json!({"post": 40, "mark": 0}),
            serde_json::json!({"post": 41, "mark": 0})
        ]
    );
    // Reading back, a new post is not seen until the owner is at the foot again.
    wheel_up(&mut rt, 600.0);
    fake.serve("/api/topics/500", long(42));
    rt.update(|st, _| refresh(st, 500));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert_eq!(writes(&fake, 500, "seen").len(), 2);
    crate::ui_tests::tap(&mut rt, "new-messages");
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert_eq!(
        writes(&fake, 500, "seen").last(),
        Some(&serde_json::json!({"post": 42, "mark": 0}))
    );
}

#[test]
fn a_draft_is_kept_across_a_relaunch() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-thread-draft-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    type_reply(&mut rt, "Half a thought");
    drop(rt);
    let mut rt = runtime(&fake, rune::prefs::Prefs::at(&file), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    assert_eq!(draft_text(&mut rt), "Half a thought");
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn unfinished_reply_name_is_tagged_after_leaving_and_returning() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        type_reply(&mut rt, "Hello @flywheel");
        rt.update(|st, _| crate::ui::back(st));
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !matches!(t.read, Read::Loading) && t.idle())
        });
        rt.update(|st, _| {
            let t = find(st, 10).unwrap();
            mention::finish(t);
            assert_eq!(mention::tags(t), ["flywheel"]);
        });

        if size != MAC {
            continue;
        }
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        type_reply(&mut rt, "Hello @flywheel");
        press(&mut rt, Key::Escape);
        rt.update(|st, _| crate::ui::back(st));
        rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
        until(&mut rt, |st| {
            shown(st).is_some_and(|t| !matches!(t.read, Read::Loading) && t.idle())
        });
        rt.update(|st, _| {
            let t = find(st, 10).unwrap();
            mention::finish(t);
            assert!(mention::tags(t).is_empty());
        });
    }
}

#[test]
fn a_refused_reply_says_why_and_keeps_the_draft() {
    for (status, body) in [
        (409, r#"{"ok":false,"error":"closed"}"#),
        (
            503,
            r#"{"ok":false,"error":"busy","detail":"Yard is busy. Please try again."}"#,
        ),
    ] {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(status, body);
        let mut rt = opened(&fake, PHONE, 10);
        type_reply(&mut rt, "Yes");
        crate::ui_tests::tap(&mut rt, "send");
        until(&mut rt, |st| shown(st).is_some_and(|t| !t.sending));
        assert!(has(&rt, "send-error"));
        if status == 503 {
            assert!(
                texts(&rt)
                    .iter()
                    .any(|text| text.contains("Yard is busy. Please try again."))
            );
        }
        assert_eq!(
            read(&mut rt, |st| shown(st).unwrap().draft.text.clone()),
            "Yes"
        );
    }
}

#[test]
fn the_draft_is_kept_when_the_owner_leaves_the_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    type_reply(&mut rt, "Half a thought");
    crate::ui_tests::tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| shown(st).is_none()));
    rt.update(|st, _| open(st, KEPT.into(), 10, "Again".into()));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        read(&mut rt, |st| shown(st).unwrap().draft.text.clone()),
        "Half a thought"
    );
}

/// The reply's height with `n` lines in it, in a window of `size`.
fn reply_height(size: (f32, f32), n: usize) -> f32 {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, size, 10);
    rt.update(move |st, _| {
        if let Screen::Thread(t) = st.top_mut() {
            t.draft = TextEdit::new("line\n".repeat(n));
        }
    });
    (0..90).map(|_| rt.frame(1.0 / 60.0)).for_each(drop);
    rect(&rt, "reply")[3]
}

#[test]
fn the_reply_box_grows_to_forty_percent_of_the_window_then_scrolls() {
    let (h, tall_h) = (MAC.1, 1400.0);
    let eight = reply_height(MAC, 8);
    let twenty = reply_height(MAC, 20);
    let sixty = reply_height(MAC, 60);
    // Past eight lines it still grows, to the share of the window's height and no further.
    assert!(twenty > eight + 20.0, "{eight} then {twenty}");
    assert!(sixty <= h * 0.4 + 0.5 && sixty > h * 0.4 - 20.0, "{sixty}");
    // A taller window lets it grow taller.
    let taller = reply_height((MAC.0, tall_h), 60);
    assert!(
        taller <= tall_h * 0.4 + 0.5 && taller > sixty + 100.0,
        "{taller}"
    );
}

#[test]
fn the_reply_box_sits_above_the_keyboard() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    rt.set_keyboard_inset(300.0);
    rt.frame(1.0 / 60.0);
    let [_, y, _, h] = rect(&rt, "reply");
    assert!(y + h <= PHONE.1 - 300.0, "{}", y + h);
}

#[test]
fn a_long_post_shows_its_first_part_and_show_more() {
    let fake = Arc::new(Fake::console());
    let text = "A line of a long post.\n".repeat(150);
    let body = serde_json::json!({"id": 500, "title": "Long", "state": "open",
        "posts": [{"id": 1, "at": 1_796_209_800_000_i64, "sender": "design",
            "kind": "reply", "text": text}]});
    fake.serve("/api/topics/500", body.to_string());
    let mut rt = opened(&fake, PHONE, 500);
    assert!(texts(&rt).contains(&"Show more".to_owned()));
    crate::ui_tests::tap(&mut rt, "more-1");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Show less".to_owned()));
}

#[test]
fn a_long_post_keeps_a_link_across_the_cut() {
    let fake = Arc::new(Fake::console());
    let target = format!("https://example.com/{}", "a".repeat(2700));
    let text = format!("Read this: [Open report]({target}) and more.");
    let body = serde_json::json!({"id": 500, "title": "Long", "state": "open",
        "posts": [{"id": 1, "at": 1_796_209_800_000_i64, "sender": "design",
            "kind": "reply", "text": text}]});
    fake.serve("/api/topics/500", body.to_string());
    let mut rt = opened(&fake, PHONE, 500);
    crate::ui_tests::tap(&mut rt, "more-1");
    rt.frame(1.0 / 60.0);
    let expanded = texts(&rt);
    assert!(
        expanded.iter().any(|w| w.contains("Open report")),
        "{expanded:?}"
    );
    assert!(
        !expanded.iter().any(|w| w.contains("](")),
        "expanded: {expanded:?}"
    );
    crate::ui_tests::tap(&mut rt, "more-1");
    rt.frame(1.0 / 60.0);
    let words = texts(&rt);
    assert!(words.iter().any(|w| w.contains("Open report")), "{words:?}");
    assert!(
        !words.iter().any(|w| w.contains("](")),
        "raw link drawn: {words:?}"
    );
    assert_eq!(
        rt.accessibility_action_by_role(
            "link",
            "Open report",
            rune::rune_a11y::Action::Click,
            None
        ),
        Ok(true)
    );
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.take_url_requests().as_slice(),
        std::slice::from_ref(&target)
    );
    let body = serde_json::json!({"id": 500, "title": "Long", "state": "open",
        "posts": [{"id": 1, "at": 1_796_209_800_000_i64, "sender": "design",
            "kind": "reply", "text": format!("Read [Open report]({target})")}]});
    fake.serve("/api/topics/500", body.to_string());
    let rt = opened(&fake, PHONE, 500);
    assert!(!texts(&rt).iter().any(|w| w == "Show more"));
}

#[test]
fn a_long_body_is_cut_at_a_line_end() {
    assert_eq!(cut("short"), None);
    let body = format!("{}\n{}", "a".repeat(1990), "b".repeat(100));
    assert_eq!(cut(&body), Some("a".repeat(1990).as_str()));
    let url = format!("https://example.com/{}", "x".repeat(2100));
    for link in [url.clone(), format!("<{url}>")] {
        let body = format!("See {link} after");
        assert_eq!(cut(&body), Some(format!("See {link}").as_str()));
    }
    let body = format!("See [report]({url})");
    assert_eq!(cut(&body), None, "a link ending the post needs no fold");
    for body in [
        format!("See `[{url}]` after"),
        format!("```\n{url}\n``` after"),
        format!("See [report]({url} after"),
        format!("See [{} not a link", "x".repeat(2100)),
    ] {
        assert!(cut(&body).is_some_and(|head| head.len() <= 2000), "{body}");
    }
    let body = format!("First line\nSee [report]({url}) after");
    assert_eq!(cut(&body), Some("First line"));
}
