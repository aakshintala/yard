//! Ticket comment journeys: words must not be lost or shown as sent on refusal, replies
//! must stay current, and older or unconfigured consoles must not offer an unusable action.
use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::tests::{opened, turn};
use super::*;
use crate::fixtures::Fake;
use crate::ui_tests::{MAC, PHONE, compare, has, read, texts, until};

fn detail(topic: Option<u64>, count: usize) -> Value {
    json!({"id":"t-1", "title":"Discuss the next step", "group":"done", "position":"closed",
        "comments":{"topic":topic,"to":"design","count":count}})
}

fn posts(n: usize) -> String {
    json!({"id":800,"title":"Comments","state":"open","mark":7,
        "members":["owner","design"], "model_pick":"auto", "effort_pick":"auto", "to":"design",
        "posts": (0..n).map(|i| json!({"id":800+i,"at":1742200000000_i64+i as i64*60000,
            "sender":if i%2==0 {"owner"} else {"design"},"kind":"post",
            "text":if i==0 {"First comment".to_owned()} else {format!("Reply {i}")}})).collect::<Vec<_>>()
    }).to_string()
}

fn fixture(n: usize) -> Arc<Fake> {
    let f = Arc::new(Fake::console());
    let mut nav: Value =
        serde_json::from_str(include_str!("../../../../yard/console/fixtures/nav.json")).unwrap();
    for role in nav["direct"].as_array_mut().unwrap() {
        role["models"] = json!(["haiku", "sonnet", "opus"]);
        role["efforts"] = json!(["low", "medium", "high"]);
    }
    f.serve("/api/nav", nav.to_string());
    f.serve(
        "/api/tickets/t-1",
        detail((n > 0).then_some(800), n).to_string(),
    );
    f.serve("/api/topics/800", posts(n));
    f
}

fn ready(st: &State) -> bool {
    matches!(st.top(), Screen::Ticket(t) if matches!(&t.read, Read::Ready(_)) && t.comments.thread().is_some_and(|c| !c.reading && !c.sending && !matches!(c.read, thread::Read::Loading)))
}

fn open(f: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = opened(f, size, "t-1");
    until(&mut rt, ready);
    rt
}

fn type_comment(rt: &mut Runtime<State>, words: &str) {
    rt.update(|_, tx| tx.scroll_into_view("reply"));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    crate::ui_tests::tap(rt, "reply");
    rt.frame(1.0 / 60.0);
    for c in words.chars() {
        crate::ui_tests::press(rt, rune::Key::Text(c.to_string()));
    }
}

fn draft(st: &State) -> String {
    match st.top() {
        Screen::Ticket(t) => t.comments.thread().unwrap().draft.text.clone(),
        _ => panic!("not a ticket"),
    }
}

fn send(rt: &mut Runtime<State>) {
    crate::ui_tests::click(rt, "send");
    until(rt, ready);
}

#[test]
fn empty_and_closed_tickets_offer_the_shared_box_but_old_servers_and_no_role_do_not() {
    let f = fixture(0);
    let mut rt = open(&f, MAC);
    assert!(has(&rt, "ticket-comments-heading"));
    assert!(has(&rt, "reply"));
    assert!(!has(&rt, "post-800"));
    assert!(has(&rt, "attach"), "the shared composer accepts files");
    for metadata in [Value::Null, json!({"topic":null,"to":null,"count":0})] {
        let mut d = detail(None, 0);
        if metadata.is_null() {
            d.as_object_mut().unwrap().remove("comments");
        } else {
            d["comments"] = metadata;
        }
        f.serve("/api/tickets/t-1", d.to_string());
        rt.update(|st, _| {
            let at = *st.nav.top();
            super::refresh(st, at);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if matches!(&t.read, Read::Ready(d) if d.comments.as_ref().is_none_or(|c| c.to.is_none()))),
        );
        assert!(!has(&rt, "ticket-comments"));
    }
}

#[test]
fn comments_are_in_order_and_only_the_newest_twenty_show_with_a_route_to_the_rest() {
    let f = fixture(23);
    let mut rt = open(&f, MAC);
    assert!(!has(&rt, "post-802"));
    assert!(has(&rt, "post-803"));
    assert!(has(&rt, "post-822"));
    let drawn = texts(&rt);
    let a = drawn.iter().position(|s| s == "Reply 3").unwrap();
    let b = drawn
        .iter()
        .position(|s| s.starts_with("Reply 22"))
        .unwrap();
    assert!(a < b);
    assert!(has(&rt, "ticket-comments-earlier"));
    crate::ui_tests::click(&mut rt, "ticket-comments-earlier");
    until(
        &mut rt,
        |st| matches!(st.top(),Screen::Thread(t) if t.id==800),
    );
}

#[test]
fn sending_reads_the_new_row_and_a_refusal_keeps_the_draft_across_tabs_and_navigation() {
    let f = fixture(0);
    f.after_write(
        "POST /api/tickets/t-1/comments",
        "/api/tickets/t-1",
        detail(Some(800), 1).to_string(),
    );
    f.after_write(
        "POST /api/tickets/t-1/comments",
        "/api/topics/800",
        posts(1),
    );
    let mut rt = open(&f, MAC);
    until(&mut rt, |_| !crate::ui::skills::loading());
    type_comment(&mut rt, "First **comment** /diagnose");
    send(&mut rt);
    until(
        &mut rt,
        |st| matches!(st.top(),Screen::Ticket(t) if matches!(&t.comments.thread().unwrap().read, thread::Read::Ready(r) if !r.posts.is_empty())),
    );
    assert!(has(&rt, "post-800"));
    assert_eq!(read(&mut rt, draft), "");
    let wrote: Vec<_> = f
        .written()
        .into_iter()
        .filter(|(_, p, _)| p.ends_with("/comments"))
        .collect();
    assert_eq!(wrote.len(), 1);
    assert_eq!(
        serde_json::from_slice::<Value>(&wrote[0].2).unwrap(),
        json!({"text":"First **comment** /diagnose", "skills":["diagnose"]})
    );
    f.answer_each(
        "/api/tickets/t-1/comments",
        &[(409, r#"{"ok":false,"error":"The role is unavailable"}"#)],
    );
    type_comment(&mut rt, "Keep these words");
    send(&mut rt);
    assert!(texts(&rt).contains(&"Not sent: The role is unavailable".to_owned()));
    turn(&mut rt, Tab::Decisions);
    turn(&mut rt, Tab::Overview);
    assert_eq!(read(&mut rt, draft), "Keep these words");
    rt.update(|st, _| {
        crate::ui::back(st);
        super::open(st, "t-1".into());
    });
    until(&mut rt, ready);
    assert_eq!(read(&mut rt, draft), "Keep these words");
}

#[test]
fn cancelling_sign_in_keeps_the_comment_and_explains_why_it_was_not_sent() {
    let f = fixture(0);
    f.answer_each(
        "/api/tickets/t-1/comments",
        &[(401, r#"{"ok":false,"error":"sign_in"}"#)],
    );
    let mut rt = open(&f, MAC);
    type_comment(&mut rt, "Keep my comment");
    crate::ui_tests::click(&mut rt, "send");
    until(&mut rt, |st| st.signin.open);
    crate::ui_tests::tap(&mut rt, "signin-cancel");
    assert_eq!(read(&mut rt, draft), "Keep my comment");
    assert!(texts(&rt).contains(&"Not sent: sign in to Yard first".to_owned()));
}

#[test]
fn events_are_thread_lines_and_do_not_use_up_the_twenty_comment_limit() {
    let f = fixture(20);
    let mut thread: Value = serde_json::from_str(&posts(20)).unwrap();
    thread["posts"].as_array_mut().unwrap().insert(1, json!({"id":900,"at":1742200000001_i64,"sender":"owner","kind":"event","text":"Thread renamed"}));
    f.serve("/api/topics/800", thread.to_string());
    let rt = open(&f, MAC);
    assert!(has(&rt, "post-800"));
    assert!(has(&rt, "post-900"));
    assert!(!has(&rt, "ticket-comments-earlier"));
    assert!(texts(&rt).contains(&"Thread renamed".to_owned()));
    // Events have no author row, unlike comments.
    let drawn = texts(&rt);
    assert_eq!(drawn.iter().filter(|s| *s == "You").count(), 10);
}

#[test]
fn replies_and_working_state_arrive_on_the_thread_schedule_without_manual_refresh() {
    let f = fixture(1);
    let mut rt = open(&f, MAC);
    let mut reply: Value = serde_json::from_str(&posts(21)).unwrap();
    reply["activity"] = json!([{"role":"design","state":"working","since":1742200000000_i64}]);
    f.serve("/api/topics/800", reply.to_string());
    for _ in 0..330 {
        rt.frame(1.0 / 60.0);
    }
    until(
        &mut rt,
        |st| matches!(st.top(),Screen::Ticket(t) if t.comments.thread().is_some_and(|c| matches!(&c.read, thread::Read::Ready(r) if r.posts.len()==21))),
    );
    assert!(has(&rt, "post-801"));
    assert!(has(&rt, "thread-working"));
    assert!(
        has(&rt, "ticket-comments-earlier"),
        "live replies crossing twenty still offer older comments"
    );
    assert!(texts(&rt).iter().any(|s| s.contains("is working")));
}

#[test]
fn heading_opens_the_thread_and_seen_receipts_wait_until_the_comments_are_visible() {
    let f = fixture(2);
    let mut d = detail(Some(800), 2);
    d["problem"] = ("A long ticket keeps comments below the viewport.\n\n".repeat(30)).into();
    f.serve("/api/tickets/t-1", d.to_string());
    let mut rt = open(&f, PHONE);
    assert!(!f.written().iter().any(|(_, p, _)| p.ends_with("/seen")));
    turn(&mut rt, Tab::Decisions);
    for _ in 0..330 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!f.written().iter().any(|(_, p, _)| p.ends_with("/seen")));
    turn(&mut rt, Tab::Overview);
    rt.update(|_, tx| tx.scroll_into_view("post-801"));
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    until(&mut rt, |_| {
        f.written().iter().any(|(_, p, b)| {
            p.ends_with("/seen") && serde_json::from_slice::<Value>(b).unwrap()["post"] == 801
        })
    });
    let seen: Vec<_> = f
        .written()
        .into_iter()
        .filter(|(_, p, _)| p.ends_with("/seen"))
        .collect();
    assert!(
        seen.iter()
            .any(|(_, _, b)| serde_json::from_slice::<Value>(b).unwrap()["post"] == 801)
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&seen[0].2).unwrap()["mark"],
        7
    );
    if seen.len() > 1 {
        assert_eq!(
            serde_json::from_slice::<Value>(&seen.last().unwrap().2).unwrap()["mark"],
            0
        );
    }
    crate::ui_tests::click(&mut rt, "ticket-comments-heading");
    until(
        &mut rt,
        |st| matches!(st.top(),Screen::Thread(t) if t.id==800),
    );
}

#[test]
fn phone_keyboard_leaves_the_focused_box_and_send_visible() {
    let f = fixture(2);
    let mut rt = open(&f, PHONE);
    type_comment(&mut rt, "A reply from the phone");
    rt.set_keyboard_inset(312.0);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    let [_, y, _, h] = crate::ui_tests::rect(&rt, "send");
    assert!(
        y >= 0.0 && y + h <= PHONE.1 - 312.0,
        "send is behind keyboard: {y} + {h}; main {:?}; area {:?}; box {:?}; focus {:?}",
        crate::ui_tests::rect(&rt, "ticket-main"),
        crate::ui_tests::rect(&rt, "ticket-area"),
        crate::ui_tests::rect(&rt, "phone-box"),
        read(&mut rt, |st| st.boxed)
    );
    assert!(has(&rt, "attach-plus"));
    assert_eq!(read(&mut rt, draft), "A reply from the phone");
}

#[test]
fn an_inflight_send_is_not_repeated_and_settles_the_kept_draft_after_leaving() {
    let f = fixture(0);
    let mut rt = open(&f, MAC);
    type_comment(&mut rt, "Send once");
    f.hold_writes();
    crate::ui_tests::click(&mut rt, "send");
    until(
        &mut rt,
        |st| matches!(st.top(),Screen::Ticket(t) if t.comments.thread().is_some_and(|c| c.sending)),
    );
    crate::ui_tests::click(&mut rt, "send");
    rt.update(|st, _| crate::ui::back(st));
    f.release_writes();
    until(&mut rt, |st| {
        crate::prefs::get::<String>(
            &st.prefs,
            &format!("draft:ticket:{}:t-1", crate::ui_tests::KEPT),
        )
        .is_none()
    });
    let writes: Vec<_> = f
        .written()
        .into_iter()
        .filter(|(_, p, _)| p.ends_with("/comments"))
        .collect();
    assert_eq!(writes.len(), 1);
    rt.update(|st, _| super::open(st, "t-1".into()));
    until(&mut rt, ready);
    assert_eq!(read(&mut rt, draft), "");
}

#[test]
fn reopening_a_ticket_during_send_cannot_send_it_twice_or_keep_an_already_sent_draft() {
    let f = fixture(0);
    let mut rt = open(&f, MAC);
    type_comment(&mut rt, "Only once after reopening");
    f.hold_writes();
    crate::ui_tests::click(&mut rt, "send");
    until(
        &mut rt,
        |st| matches!(st.top(),Screen::Ticket(t) if t.comments.thread().is_some_and(|c| c.sending)),
    );
    rt.update(|st, _| {
        crate::ui::back(st);
        super::open(st, "t-1".into());
    });
    until(
        &mut rt,
        |st| matches!(st.top(),Screen::Ticket(t) if matches!(t.read,Read::Ready(_))),
    );
    assert!(read(
        &mut rt,
        |st| matches!(st.top(),Screen::Ticket(t) if t.comments.thread().is_some_and(|c| c.sending))
    ));
    crate::ui_tests::click(&mut rt, "send");
    f.release_writes();
    until(&mut rt, ready);
    assert_eq!(read(&mut rt, draft), "");
    assert_eq!(
        f.written()
            .iter()
            .filter(|(_, p, _)| p.ends_with("/comments"))
            .count(),
        1
    );
}

#[test]
fn inflight_comments_settle_on_every_ticket_tab_on_success_and_refusal() {
    for tab in [Tab::Activity, Tab::Decisions, Tab::Runs] {
        for refused in [false, true] {
            let f = fixture(2);
            if refused {
                f.answer_each(
                    "/api/tickets/t-1/comments",
                    &[(409, r#"{"ok":false,"error":"The role is unavailable"}"#)],
                );
            }
            let mut rt = open(&f, MAC);
            type_comment(&mut rt, "Do not lose this comment");
            f.hold_before_write();
            crate::ui_tests::click(&mut rt, "send");
            until(
                &mut rt,
                |st| matches!(st.top(), Screen::Ticket(t) if t.comments.thread().unwrap().sending),
            );
            turn(&mut rt, tab);
            assert!(
                read(&mut rt, |st| !matches!(
                    st.conversation_top(),
                    Screen::Thread(_)
                )),
                "hidden comments must not become the active conversation"
            );
            f.release_before_write();
            until(&mut rt, ready);
            assert!(read(&mut rt, |st| crate::prefs::get::<Value>(
                &st.prefs,
                &format!("unsure:thread:{}:{}", crate::ui_tests::KEPT, u64::MAX - 1)
            )
            .is_none()));
            turn(&mut rt, Tab::Overview);
            assert_eq!(
                read(&mut rt, draft),
                if refused {
                    "Do not lose this comment"
                } else {
                    ""
                }
            );
            assert_eq!(
                texts(&rt).contains(&"Not sent: The role is unavailable".to_owned()),
                refused
            );
        }
    }
}

#[test]
fn submitted_comment_picks_yield_to_remote_changes_but_keep_newer_local_choices() {
    for newer in [false, true] {
        let f = fixture(2);
        let mut rt = open(&f, MAC);
        type_comment(&mut rt, "Use this pick once");
        crate::ui_tests::click(&mut rt, "reply-model");
        crate::ui_tests::click(&mut rt, "model-sonnet");
        crate::ui_tests::click(&mut rt, "reply-model");
        crate::ui_tests::click(&mut rt, "effort-high");
        f.hold_writes();
        crate::ui_tests::click(&mut rt, "send");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Ticket(t) if t.comments.thread().unwrap().sending),
        );
        if newer {
            rt.update(|st, _| {
                let Screen::Thread(t) = st.conversation_top() else {
                    panic!("no conversation")
                };
                thread::pick(
                    st,
                    t.id,
                    crate::ui::model_pick::Group::Model,
                    Some("opus".into()),
                );
            });
        }
        let mut remote: Value = serde_json::from_str(&posts(2)).unwrap();
        remote["model_pick"] = "haiku".into();
        remote["effort_pick"] = "low".into();
        f.serve("/api/topics/800", remote.to_string());
        f.release_writes();
        until(&mut rt, ready);
        rt.update(|st, _| {
            let Screen::Thread(t) = st.conversation_top() else {
                panic!("no conversation")
            };
            thread::refresh(st, t.id);
        });
        until(&mut rt, ready);
        type_comment(&mut rt, "Do not overwrite the remote pick");
        // The shared picker must now display the read-back, unless a newer local pick waits.
        let drawn = texts(&rt).join(" ");
        assert!(
            drawn
                .to_lowercase()
                .contains(if newer { "opus" } else { "haiku" }),
            "{drawn}"
        );
        send(&mut rt);
        let writes: Vec<_> = f
            .written()
            .into_iter()
            .filter(|(_, p, _)| p.ends_with("/comments"))
            .collect();
        let body: Value = serde_json::from_slice(&writes[1].2).unwrap();
        assert_eq!(
            body.get("model").and_then(Value::as_str),
            newer.then_some("opus")
        );
        assert!(
            body.get("effort").is_none(),
            "the submitted effort must not be sent again"
        );
    }
}

#[test]
fn comment_picks_settle_on_read_back_but_stay_queued_after_refusal() {
    for refused in [false, true] {
        let f = fixture(2);
        let mut rt = open(&f, MAC);
        type_comment(&mut rt, "Check this send");
        crate::ui_tests::click(&mut rt, "reply-model");
        crate::ui_tests::click(&mut rt, "model-sonnet");
        if refused {
            f.answer_each(
                "/api/tickets/t-1/comments",
                &[(409, r#"{"ok":false,"error":"Try later"}"#)],
            );
        } else {
            let mut th: Value = serde_json::from_str(&posts(3)).unwrap();
            th["posts"][2]["text"] = "Check this send".into();
            th["posts"][2]["at"] = json!(crate::ui_tests::NOW + 1000);
            th["model_pick"] = "sonnet".into();
            f.after_write(
                "POST /api/tickets/t-1/comments",
                "/api/topics/800",
                th.to_string(),
            );
            f.lose_writes(true);
        }
        send(&mut rt);
        until(&mut rt, |st| {
            draft(st) == if refused { "Check this send" } else { "" }
        });
        f.answer_writes(200, r#"{"ok":true}"#);
        let mut remote: Value = serde_json::from_str(&posts(3)).unwrap();
        remote["model_pick"] = "haiku".into();
        f.serve("/api/topics/800", remote.to_string());
        rt.update(|st, _| {
            let Screen::Thread(t) = st.conversation_top() else {
                panic!("no conversation")
            };
            thread::refresh(st, t.id);
        });
        until(&mut rt, ready);
        if !refused {
            type_comment(&mut rt, "Next comment");
        }
        send(&mut rt);
        let writes: Vec<_> = f
            .written()
            .into_iter()
            .filter(|(_, p, _)| p.ends_with("/comments"))
            .collect();
        let body: Value = serde_json::from_slice(&writes.last().unwrap().2).unwrap();
        assert_eq!(
            body.get("model").and_then(Value::as_str),
            refused.then_some("sonnet")
        );
    }
}

#[test]
fn ticket_quotes_insert_text_without_claiming_a_per_comment_reply() {
    for n in [1, 2] {
        for selected in [false, true] {
            let f = fixture(n);
            let mut rt = open(&f, MAC);
            type_comment(&mut rt, "My comment");
            if selected {
                rt.update(|st, tx| {
                    let Screen::Thread(t) = st.conversation_top() else {
                        panic!("no conversation")
                    };
                    st.acts.selected = Some((
                        crate::ui::post_actions::At {
                            thread: t.id,
                            post: 800,
                            entry: false,
                            root: true,
                            direct: false,
                        },
                        "First comment".into(),
                    ));
                    crate::ui::post_actions::quote_selected(st, tx);
                });
            } else {
                rt.update(thread::quote_last);
            }
            rt.frame(1.0 / 60.0);
            assert!(
                !has(&rt, "quoting"),
                "ticket comments must not promise an individual reply target"
            );
            if selected {
                assert!(read(&mut rt, draft).contains("> First comment"));
            }
            send(&mut rt);
            let writes: Vec<_> = f
                .written()
                .into_iter()
                .filter(|(_, p, _)| p.ends_with("/comments"))
                .collect();
            let body: Value = serde_json::from_slice(&writes[0].2).unwrap();
            assert!(body.get("reply_to").is_none());
            assert!(body["text"].as_str().unwrap().contains("My comment"));
            if selected {
                assert!(body["text"].as_str().unwrap().contains("> First comment"));
            }
        }
    }
}

#[test]
fn first_comment_picker_offers_only_the_destination_roles_advertised_capabilities() {
    for size in [MAC, PHONE] {
        // Missing capabilities are an older server; empty ones are a role with no picks.
        for (models, efforts, offered, sonnet, low) in [
            (None, None, false, false, false),
            (Some(json!([])), Some(json!([])), false, false, false),
            (Some(json!(["haiku"])), Some(json!([])), true, false, false),
            (
                Some(json!(["haiku", "sonnet"])),
                Some(json!(["low"])),
                true,
                true,
                true,
            ),
        ] {
            let f = fixture(0);
            let mut nav: Value =
                serde_json::from_str(include_str!("../../../../yard/console/fixtures/nav.json"))
                    .unwrap();
            for role in nav["direct"].as_array_mut().unwrap() {
                if role["role"] == "design" {
                    for (key, value) in [("models", &models), ("efforts", &efforts)] {
                        match value {
                            Some(v) => {
                                role[key] = v.clone();
                            }
                            None => {
                                role.as_object_mut().unwrap().remove(key);
                            }
                        }
                    }
                } else {
                    // Another role's richer support must not leak into this ticket's offer.
                    role["models"] = json!(["haiku", "sonnet", "opus"]);
                    role["efforts"] = json!(["low", "medium", "high"]);
                }
            }
            f.serve("/api/nav", nav.to_string());
            let mut rt = open(&f, size);
            type_comment(&mut rt, "Check supported choices");
            assert_eq!(has(&rt, "reply-model"), offered);
            if offered {
                crate::ui_tests::click(&mut rt, "reply-model");
                assert!(has(&rt, "model-haiku"));
                assert!(!has(&rt, "model-opus"));
                assert_eq!(has(&rt, "model-sonnet"), sonnet);
                assert_eq!(has(&rt, "effort-low"), low);
                assert!(!has(&rt, "effort-medium"));
                assert!(!has(&rt, "effort-high"));
            }
        }
    }
}

#[test]
fn ticket_model_picks_apply_to_the_first_and_later_comment() {
    for (n, size) in [(0, PHONE), (0, MAC), (2, PHONE), (2, MAC)] {
        let f = fixture(n);
        let mut rt = open(&f, size);
        type_comment(&mut rt, "Use my chosen model");
        crate::ui_tests::click(&mut rt, "reply-model");
        crate::ui_tests::click(&mut rt, "model-sonnet");
        crate::ui_tests::click(&mut rt, "reply-model");
        crate::ui_tests::click(&mut rt, "effort-high");
        send(&mut rt);
        let writes: Vec<_> = f
            .written()
            .into_iter()
            .filter(|(_, p, _)| p.ends_with("/comments"))
            .collect();
        assert_eq!(writes.len(), 1);
        let body: Value = serde_json::from_slice(&writes[0].2).unwrap();
        assert_eq!(body["model"], "sonnet");
        assert_eq!(body["effort"], "high");
    }
}

#[test]
fn ticket_message_menu_and_reactions_work_without_reply_in_thread() {
    for size in [PHONE, MAC] {
        let f = fixture(2);
        let mut rt = open(&f, size);
        rt.update(|_, tx| tx.scroll_into_view("acts-801"));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let [x, y, w, h] = crate::ui_tests::rect(&rt, "acts-801");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        if size == PHONE {
            rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
            for _ in 0..45 {
                rt.frame(1.0 / 60.0);
            }
            rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
        } else {
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
        }
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "menu-copy"));
        assert!(!has(&rt, "menu-reply"));
        assert!(
            !has(&rt, "menu-unread"),
            "ticket comments cannot mark a synthetic topic unread"
        );
        assert!(
            !has(&rt, "menu-read"),
            "ticket comments cannot mark a synthetic topic read"
        );
        crate::ui_tests::tap(&mut rt, "menu-copy");
        rt.update(|st, tx| {
            let Screen::Thread(t) = st.conversation_top() else {
                panic!("no conversation")
            };
            crate::ui::post_actions::react(
                st,
                crate::ui::post_actions::At {
                    thread: t.id,
                    post: 801,
                    entry: false,
                    root: true,
                    direct: false,
                },
                "👍".into(),
                tx,
            );
        });
        until(&mut rt, |_| {
            f.written()
                .iter()
                .any(|(_, p, _)| p.ends_with("/api/posts/801/reactions"))
        });
        assert!(has(&rt, "acts-801-chip-0"));
        crate::ui_tests::tap(&mut rt, "acts-801-chip-0");
        until(&mut rt, |_| {
            f.written().iter().any(|(m, p, _)| {
                *m == crate::client::Method::Delete && p.ends_with("/api/posts/801/reactions")
            })
        });
        assert!(!has(&rt, "acts-801-chip-0"));
        assert!(texts(&rt).iter().any(|s| s.starts_with("First comment")));
    }
}

#[test]
fn ticket_comments_draw_on_phone_and_mac_with_and_without_posts_light_and_dark() {
    for (size, tag) in [(PHONE, "phone"), (MAC, "mac")] {
        for (n, contents) in [(0, "empty"), (2, "replies")] {
            for dark in [false, true] {
                let f = fixture(n);
                let mut rt = open(&f, size);
                rt.set_system_dark(dark);
                rt.frame(1.0 / 60.0);
                let shade = if dark { "dark" } else { "light" };
                compare(
                    &mut rt,
                    &format!("ticket-comments-{contents}-{tag}-{shade}"),
                );
            }
        }
    }
}
