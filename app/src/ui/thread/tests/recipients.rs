//! The reply box's recipient line follows the draft and the latest thread read.

use super::*;
use serde_json::json;

#[test]
fn recipients_follow_draft_quote_and_server_refresh() {
    let fake = Arc::new(Fake::console());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread["reply_goes_to"] = json!({"lead": ["design"], "waiting": ["flywheel"]});
    fake.serve("/api/topics/10", thread.to_string());
    let mut rt = opened(&fake, PHONE, 10);
    assert!(!has(&rt, "reply-goes-to"));
    type_reply(&mut rt, "Hello");
    assert!(
        texts(&rt)
            .iter()
            .any(|s| s == "Goes to design, and flywheel, who is waiting on you")
    );
    rt.update(|st, _| {
        if let Screen::Thread(t) = st.top_mut() {
            t.quoting = Some(12);
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt)
            .iter()
            .any(|s| s == "Goes to design, and flywheel, who is waiting on you")
    );
    thread["reply_goes_to"] = json!({"lead": ["switchyard"], "waiting": []});
    fake.serve("/api/topics/10", thread.to_string());
    rt.update(|st, _| {
        if let Screen::Thread(t) = st.top_mut() {
            t.quoting = None;
        }
        refresh(st, 10);
    });
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert!(texts(&rt).iter().any(|s| s == "Goes to switchyard"));
    thread.as_object_mut().unwrap().remove("reply_goes_to");
    fake.serve("/api/topics/10", thread.to_string());
    rt.update(|st, _| refresh(st, 10));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert!(!has(&rt, "reply-goes-to"));
}

#[test]
fn tags_choose_recipients_on_both_boxes() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut thread: serde_json::Value =
            serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                .unwrap();
        thread["reply_goes_to"] = json!({"lead": ["switchyard"], "waiting": ["design"]});
        fake.serve("/api/topics/10", thread.to_string());
        let mut rt = opened(&fake, size, 10);
        type_reply(&mut rt, "@flywheel ");
        assert!(
            texts(&rt)
                .iter()
                .any(|s| s == "Goes to flywheel, and design, who is waiting on you")
        );
        type_reply(&mut rt, "@design ");
        assert!(texts(&rt).iter().any(|s| s == "Goes to flywheel, design"));
        for _ in 0..if size == MAC { 2 } else { 8 } {
            press(&mut rt, Key::Backspace);
        }
        assert!(
            texts(&rt)
                .iter()
                .any(|s| s == "Goes to flywheel, and design, who is waiting on you")
        );
    }
}

#[test]
fn all_and_older_server_show_tags() {
    let fake = Arc::new(Fake::console());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread.as_object_mut().unwrap().remove("reply_goes_to");
    fake.serve("/api/topics/10", thread.to_string());
    let mut rt = opened(&fake, PHONE, 10);
    type_reply(&mut rt, "@all ");
    assert!(texts(&rt).iter().any(|s| s == "Goes to everyone"));
}

#[test]
fn labels_include_chief_and_files_alone_show_the_line() {
    let fake = Arc::new(Fake::console());
    let mut nav: serde_json::Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["chief"] = json!({"name": "Chief Night Owl", "mark": {"glyph": "key", "colour": "green"}, "picture": null});
    fake.serve("/api/nav", nav.to_string());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    thread["reply_goes_to"] = json!({"lead": ["chief"], "waiting": []});
    fake.serve("/api/topics/10", thread.to_string());
    let mut rt = opened(&fake, PHONE, 10);
    paste_image(&mut rt);
    assert!(texts(&rt).iter().any(|s| s == "Goes to Chief Night Owl"));
}

#[test]
fn line_is_hidden_for_edit_and_standup() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    type_reply(&mut rt, "Hello");
    assert!(has(&rt, "reply-goes-to"));
    rt.update(|st, tx| crate::ui::thread::edit::begin(st, 10, 13, tx));
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "reply-goes-to"));
    let mut standup = opened(&fake, PHONE, 9);
    type_reply(&mut standup, "Hello");
    assert!(!has(&standup, "reply-goes-to"));
}

#[test]
fn recipient_line_draws_on_both_devices_and_modes() {
    for (size, device) in [(PHONE, "phone"), (MAC, "mac")] {
        for dark in [false, true] {
            let fake = Arc::new(Fake::console());
            let mut thread: serde_json::Value =
                serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                    .unwrap();
            thread["reply_goes_to"] = json!({"lead": ["flywheel"], "waiting": ["design"]});
            fake.serve("/api/topics/10", thread.to_string());
            let mut rt = opened(&fake, size, 10);
            rt.set_system_dark(dark);
            type_reply(&mut rt, "Thanks for the update");
            compare(
                &mut rt,
                &format!(
                    "reply-recipients-{device}-{}",
                    if dark { "dark" } else { "light" }
                ),
            );
            if size == PHONE && !dark {
                rt.set_system_text_scale(3.0);
                rt.frame(1.0 / 60.0);
                compare(&mut rt, "reply-recipients-phone-largest");
            }
        }
    }
}

#[test]
fn quotes_choose_role_or_fall_back_and_removing_quote_updates() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    for (post, expected) in [(10, "design"), (11, "design"), (15, "flywheel")] {
        rt.update(move |st, _| {
            if let Screen::Thread(t) = st.top_mut() {
                t.quoting = Some(post);
            }
        });
        rt.frame(1.0 / 60.0);
        assert!(
            texts(&rt)
                .iter()
                .any(|s| s == &format!("Goes to {expected}"))
        );
    }
    rt.update(|st, _| {
        if let Screen::Thread(t) = st.top_mut() {
            t.quoting = None;
        }
    });
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "reply-goes-to"));
}
