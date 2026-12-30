//! A non-conversation screen can host the real list/composer and exercise its callbacks.
//! These prevent lost drafts and silent no-op sends (or writes into the conversation below it).

use std::sync::Arc;

use rune::{App, AppSpec, Cx, El, Key, Runtime, TouchPhase, col, text};
use rune_kit::Kit;
use serde_json::{Value, json};

use super::Conversation;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui::{self, Screen, State, channel, thread};
use crate::ui_tests::{
    KEPT, MAC, PHONE, device_for, has, headless, home_settled, kept, press, read, rect, tap, until,
};

/// The test host supplies only its header and shell, as a future ticket integration will.
/// Everything under it, including its overlays, is the existing conversation implementation.
fn view(st: &State, cx: &mut Cx<State>) -> El {
    let host = *st.nav.top();
    if !st.hosted_conversations.iter().any(|(id, _)| *id == host) {
        return ui::view(st, cx);
    }
    let k = Kit::neutral(false);
    let mut device = st.device.clone();
    device.pane = [cx.window_size().0, cx.window_size().1];
    device.picking = st.picking.as_ref().map(|p| p.to);
    device.boxed.on = st.boxed;
    device.boxed.menu = st.plus;
    device.boxed.tall = cx.window_size().1;
    st.width.set(cx.window_size().0);
    let shell = col()
        .w_full()
        .h_full()
        .child(text("Ticket host header").key("host-header"));
    let body = Conversation::hosted(st, host, shell, &k, &device);
    let mut layers = Vec::new();
    ui::phone_box::menu(st, &k, &mut layers);
    ui::mac_box::layer(st, &k, cx, &mut layers);
    ui::model_pick::menu(st, &k, &mut layers);
    ui::post_actions::layer(st, &k, cx, &mut layers);
    ui::thread::menu::layer(st, &k, cx, &mut layers);
    rune_kit::root(body, layers)
}

fn runtime(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut nav: Value =
        serde_json::from_str(include_str!("../../../../yard/console/fixtures/nav.json")).unwrap();
    for role in nav["direct"].as_array_mut().unwrap() {
        role["models"] = json!(["opus"]);
        role["efforts"] = json!(["high"]);
    }
    fake.serve("/api/nav", nav.to_string());
    let spec = AppSpec {
        poll: Some(ui::poll),
        ..AppSpec::new("Host", size, ui::launch, view)
    };
    let app = App::new(spec).on_key_capture(ui::keys);
    let handle = app.handle();
    let fetch = Arc::clone(fake);
    let device = device_for(size);
    let mut rt = headless(
        app.init(move || State::new(fetch, kept(KEPT), device, Some(handle))),
        size,
    );
    rt.frame(0.0);
    rt.update(|st, _| {
        ui::signin::decline(st);
        ui::home::refresh(st);
    });
    until(&mut rt, home_settled);
    rt
}

fn type_in(rt: &mut Runtime<State>, key: &str, words: &str) {
    tap(rt, key);
    for c in words.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn writes(fake: &Fake, tail: &str) -> Vec<Value> {
    fake.written()
        .iter()
        .filter(|(m, url, _)| *m == Method::Json && url.ends_with(tail))
        .map(|(_, _, body)| serde_json::from_slice(body).unwrap())
        .collect()
}

#[test]
fn a_ticket_host_can_edit_and_send_channel_and_direct_drafts_without_touching_the_channel_below() {
    for size in [PHONE, MAC] {
        for place in [
            channel::Place::Channel(
                crate::client::topics::Channel::Work("identities".into()),
                "identities".into(),
            ),
            channel::Place::Role("coordinator".into()),
        ] {
            let direct = matches!(place, channel::Place::Role(_));
            let fake = Arc::new(Fake::console());
            fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
            let mut rt = runtime(&fake, size);
            rt.update(move |st, _| {
                channel::open(
                    st,
                    channel::Place::Channel(
                        crate::client::topics::Channel::General,
                        "General".into(),
                    ),
                );
                ui::ticket::open(st, "t-1".into());
                let host = *st.nav.top();
                Conversation::attach_channel(st, host, place);
            });
            until(
                &mut rt,
                |st| matches!(st.conversation_top(), Screen::Channel(c) if matches!(c.read, channel::Read::Ready)),
            );
            assert!(read(&mut rt, |st| matches!(st.top(), Screen::Ticket(_))));
            assert!(has(&rt, "host-header") && has(&rt, "channel-list"));
            // Check the row's contents, not just the virtual list's outer container.
            // Direct's receipt also proves its visible-row callback reaches hosted state.
            let message = if direct { "message-91" } else { "entry-80" };
            assert!(
                has(&rt, message),
                "hosted row {message} is missing at {size:?}"
            );
            if direct {
                until(&mut rt, |_| {
                    !writes(&fake, "/api/topics/90/seen").is_empty()
                });
                assert_eq!(writes(&fake, "/api/topics/90/seen")[0]["post"], 91);
            }
            type_in(&mut rt, "compose-text", "Hosted message");
            tap(&mut rt, "compose-model");
            tap(&mut rt, "model-opus");
            if size == PHONE {
                tap(&mut rt, "compose-send");
            } else {
                tap(&mut rt, "compose-text");
                press(&mut rt, Key::Enter);
            }
            until(
                &mut rt,
                |st| matches!(st.conversation_top(), Screen::Channel(c) if !c.sending && c.draft.blank()),
            );
            let sent = writes(&fake, "/api/topics");
            assert_eq!(sent.len(), 1);
            assert_eq!(sent[0]["text"], "Hosted message");
            assert_eq!(sent[0]["model"], "opus");
            assert!(read(&mut rt, |st| st.screens.iter().all(
                |(_, s)| !matches!(s, Screen::Channel(c) if !c.draft.blank())
            )));
        }
    }
}

#[test]
fn a_ticket_host_keeps_thread_drafts_errors_menus_and_reactions_live() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        let mut rt = runtime(&fake, size);
        rt.update(|st, _| thread::open(st, KEPT.into(), 90, "Underlying thread".into()));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.idle()),
        );
        rt.update(|st, _| {
            ui::ticket::open(st, "t-1".into());
            let host = *st.nav.top();
            Conversation::attach_thread(st, host, KEPT.into(), 90, "Hosted thread".into());
        });
        until(
            &mut rt,
            |st| matches!(st.conversation_top(), Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_)) && t.idle()),
        );
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Ticket(_))));
        assert!(has(&rt, "host-header") && has(&rt, "body-91"));
        let [x, y, w, h] = rect(&rt, "acts-91");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        if size == PHONE {
            rt.touch(1, TouchPhase::Started, x, y, 0.0);
            for _ in 0..45 {
                rt.frame(1.0 / 60.0);
            }
            rt.touch(1, TouchPhase::Ended, x, y, 0.8);
        } else {
            rt.secondary_down(x, y);
            rt.secondary_up(x, y);
        }
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "menu-reply") && has(&rt, "menu-copy"));
        tap(&mut rt, "menu-reply");
        assert!(has(&rt, "quoting"));
        // Reaction writes and their optimistic state update must reach the hosted read.
        rt.update(|st, tx| {
            ui::post_actions::react(
                st,
                ui::post_actions::At {
                    thread: 90,
                    post: 91,
                    entry: false,
                    root: false,
                    direct: false,
                },
                "👍".into(),
                tx,
            )
        });
        until(&mut rt, |_| {
            writes(&fake, "/api/posts/91/reactions").len() == 1
        });
        assert!(has(&rt, "acts-91-chip-0"));
        tap(&mut rt, "acts-91-chip-0");
        until(&mut rt, |_| {
            fake.written()
                .iter()
                .any(|(m, url, _)| *m == Method::Delete && url.ends_with("/api/posts/91/reactions"))
        });
        assert!(!has(&rt, "acts-91-chip-0"));
        type_in(&mut rt, "reply", "Keep my words");
        fake.answer_writes(403, r#"{"error":"forbidden"}"#);
        tap(&mut rt, "send");
        until(
            &mut rt,
            |st| matches!(st.conversation_top(), Screen::Thread(t) if !t.sending && t.error().is_some()),
        );
        assert!(has(&rt, "send-error"));
        assert_eq!(
            read(&mut rt, |st| match st.conversation_top() {
                Screen::Thread(t) => t.draft.text.clone(),
                _ => unreachable!(),
            }),
            "Keep my words"
        );
        assert!(read(&mut rt, |st| st.screens.iter().all(
            |(_, s)| !matches!(s, Screen::Thread(t) if !t.draft.text.is_empty())
        )));
        fake.answer_writes(200, r#"{"ok":true,"text":"Sent","post":99}"#);
        if size == PHONE {
            tap(&mut rt, "send");
        } else {
            tap(&mut rt, "reply");
            press(&mut rt, Key::Enter);
        }
        until(
            &mut rt,
            |st| matches!(st.conversation_top(), Screen::Thread(t) if !t.sending && t.draft.text.is_empty()),
        );
        let sent = writes(&fake, "/api/topics/90/reply");
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[1]["text"], "Keep my words");
        assert_eq!(sent[1]["reply_to"], json!(91));
        rt.update(ui::thread::find_in);
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "find-field"));
        tap(&mut rt, "find-close");
        assert!(!has(&rt, "find-field"));
        rt.update(|st, _| ui::back(st));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(read(&mut rt, |st| st.hosted_conversations.is_empty()));
    }
}
