//! The thread's bar: "Thread" and the place, with no title, then its controls: from 900 points
//! they end ⋯, Expand and Close, and below it Back leads (console-api.md, The thread's bar;
//! D-734-1).
//!
//! The place opens what the thread is in.

use rune::{El, col, el, text};
use rune_kit::{Button, ButtonVariant, Kit};

use super::Thread;
use crate::client::thread as client;
use crate::client::topics::Channel;
use crate::ui::Fit as _;
use crate::ui::channel::{self, Place};
use crate::ui::{Device, State, card, compose, home, icons, split};

pub(in crate::ui) mod moving;

/// Where the thread is: its channel, the role of a Direct thread, or General, and the screen
/// that opens it (console-api.md, The thread's bar, The place).
pub(super) fn place(t: &Thread, thread: &client::Thread) -> (String, Place) {
    if let Some(slug) = &thread.work {
        let name = t
            .nav
            .as_ref()
            .and_then(|n| n.works.iter().find(|w| &w.slug == slug))
            .map_or_else(|| slug.clone(), |w| w.name.clone());
        let shown = format!("#{slug}");
        return (shown, Place::Channel(Channel::Work(slug.clone()), name));
    }
    if let Some(role) = thread.direct_role() {
        return (home::name(role), Place::Role(role.to_owned()));
    }
    (
        "General".to_owned(),
        Place::Channel(Channel::General, "General".to_owned()),
    )
}

/// The reply box's placeholder: "Message <place>" on iPhone (app.md, The box on iPhone), and
/// "Reply" on the Mac or before the thread is read.
/// None while the box holds a file or a list or quote mark (`compose::placeholder`).
pub(super) fn placeholder(t: &Thread, phone: bool) -> String {
    let words = match &t.read {
        super::Read::Ready(thread) if phone => format!("Message {}", place(t, thread).0),
        _ => "Reply".to_owned(),
    };
    compose::placeholder(&t.draft, !t.files.is_empty(), words)
}

/// The header: Back below 900 points, "Thread" and the place, which opens it, then from 900
/// points the subscribers (`subscribers.rs`), the rail's glyph, the thread's ⋯, then Expand and Close from 900 points (`wide`). No title (D-734-1).
pub(super) fn bar(
    t: &Thread,
    thread: Option<&client::Thread>,
    back: bool,
    wide: bool,
    k: &Kit,
    device: &Device,
) -> El {
    let mut bar = card::bar(device)
        .key("thread-bar")
        // At a large text size the rail's control takes a line of its own, not the side.
        .flex_wrap();
    if back && !wide {
        bar = bar.child(icons::back(k));
    }
    bar = bar.child(card::title("Thread", device, k).key("thread-heading"));
    if let Some(thread) = thread {
        let (shown, to) = place(t, thread);
        bar = bar.child(
            el().grow(1.0).min_w(0.0).child(
                text(shown.clone())
                    .font(k.ty.ui)
                    .color(k.c.text_muted)
                    .min_w(0.0)
                    .fit(k)
                    .key("thread-place")
                    .role("link")
                    .label(shown)
                    .on_press(move |st: &mut State| {
                        // Under 900 points the thread is drawn alone: it closes so the place shows.
                        if st.width.get() < crate::ui::WIDE {
                            crate::ui::back(st);
                        }
                        // The thread's own home: from 900 it stays beside it.
                        if !crate::ui::places::go(st, to.clone()) {
                            channel::open(st, to.clone());
                        }
                    }),
            ),
        );
    }
    // The place takes the room left, so the controls stay at the end at every text size.
    if thread.is_none() {
        let failed = matches!(t.read, super::Read::Failed);
        bar = bar
            .children(card::waiting(failed, device, k))
            .child(el().grow(1.0));
    }
    let bar = bar
        .children(thread.and_then(|th| super::subscribers::control(t, th, wide, k)))
        .children(thread.and_then(|th| moving::control(t, th, k)))
        .children(thread.and_then(|th| super::rail::control(t, th, wide, k)))
        .children(super::menu::trigger(t.id, t.title.clone(), thread, k))
        .children((wide && thread.is_some()).then(|| expand(t.id, k)))
        .children(wide.then(|| close(k)));
    if !card::on(device) {
        return bar;
    }
    col()
        .w_full()
        .child(bar)
        .children(card::on(device).then(|| card::rule(device, k)))
}

/// Expand, from 900 points: the thread covers the channel, and the button reads "Collapse
/// thread" and puts the channel back (console-api.md, Expand). Where the thread covers it
/// already for want of room, it stays by itself once the window has room (console-api.md, "A
/// narrow window"). It lasts until the thread is closed; the app keeps no address, so nothing
/// else keeps it.
fn expand(id: u64, k: &Kit) -> El {
    let solo = split::solo();
    Button::new(if solo { "Collapse thread" } else { "Expand" })
        .variant(ButtonVariant::Ghost)
        .on_press(move |st: &mut State| crate::ui::expand(st, id, !solo))
        .build(k)
        .key("thread-expand")
}

/// Close, from 900 points: the thread closes and what is under it takes the window
/// (console-api.md, Closing).
fn close(k: &Kit) -> El {
    icons::glyph(&icons::CLOSE, "Close")
        .on_press(crate::ui::places::close_thread)
        .build(k)
        .key("thread-close")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::Screen;
    use crate::ui::thread::tests::opened;
    use crate::ui_tests::{PHONE, WIDE, has, read, rect, texts};

    /// The texts drawn inside the thread's bar.
    fn bar_texts(rt: &Runtime<State>) -> Vec<String> {
        let [x, y, w, h] = rect(rt, "thread-bar");
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .filter(|e| !e.exiting)
            .filter(|e| {
                let [ex, ey, ew, eh] = e.rect;
                ex >= x && ey >= y && ex + ew <= x + w + 0.5 && ey + eh <= y + h + 0.5
            })
            .filter_map(|e| e.text)
            .filter(|t| !t.is_empty())
            .collect()
    }

    #[test]
    fn the_bar_reads_thread_and_the_place_and_no_screen_draws_the_title() {
        let fake = Arc::new(Fake::console());
        for size in [WIDE, PHONE] {
            let rt = opened(&fake, size, 10);
            // A card's header row is 52 tall; the phone's bar keeps its 48.
            let head = if size == WIDE { 52.0 } else { 48.0 };
            assert_eq!(rect(&rt, "thread-bar")[3], head);
            let bar = bar_texts(&rt);
            assert!(bar.contains(&"Thread".to_owned()), "{bar:?}");
            assert!(bar.contains(&"#identities".to_owned()), "{bar:?}");
            let title = "Touch ID on every answer";
            assert!(
                !bar.iter().any(|t| t.contains(title)),
                "the bar holds no title: {bar:?}"
            );
            assert!(
                !has(&rt, "thread-whole-title"),
                "the first block holds no title"
            );
            let top = rect(&rt, "thread-top");
            assert!(
                top[1] < rect(&rt, "day-10")[1],
                "the first block comes first"
            );
            assert!(
                !has(&rt, "thread-members"),
                "the first block holds no members"
            );
        }
    }

    #[test]
    fn the_place_is_the_channel_the_direct_role_or_general_and_opens_it() {
        let fake = Arc::new(Fake::console());
        let identities = Place::Channel(Channel::Work("identities".into()), "Identities".into());
        // Under 900 points the thread closes and the channel shows; from 900 the channel
        // takes the main column and the thread stays in the rail.
        for (size, rail) in [(PHONE, false), (WIDE, true)] {
            let mut rt = opened(&fake, size, 10);
            crate::ui_tests::tap(&mut rt, "thread-place");
            rt.frame(1.0 / 60.0);
            let (channel, thread) = read(&mut rt, |st| {
                let channel = st
                    .open()
                    .any(|s| matches!(s, Screen::Channel(c) if c.place == identities));
                (channel, matches!(st.top(), Screen::Thread(_)))
            });
            assert!(channel, "the channel opens at {size:?}");
            assert_eq!(
                thread, rail,
                "the thread stays in the rail only from 900: {size:?}"
            );
        }
        let base = serde_json::json!({"id": 500, "title": "T", "state": "open", "posts": []});
        let mut direct = base.clone();
        direct["members"] = serde_json::json!(["owner", "design"]);
        direct["ticket"] = serde_json::json!("t-9");
        let mut note = direct.clone();
        note["triage_note"] = serde_json::json!(true);
        note["root_tags"] = serde_json::json!(["design"]);
        let general = Place::Channel(Channel::General, "General".into());
        for (body, shown, to) in [
            (direct, "Design", Place::Role("design".into())),
            (note, "General", general),
        ] {
            fake.serve("/api/topics/500", body.to_string());
            let mut rt = opened(&fake, PHONE, 500);
            assert!(bar_texts(&rt).contains(&shown.to_owned()), "{shown}");
            assert!(texts(&rt).contains(&"About t-9.".to_owned()));
            assert!(
                !has(&rt, "thread-members"),
                "the first block holds no members"
            );
            crate::ui_tests::tap(&mut rt, "thread-place");
            rt.frame(1.0 / 60.0);
            let opened = read(&mut rt, |st| {
                st.open()
                    .any(|s| matches!(s, Screen::Channel(c) if c.place == to))
            });
            assert!(opened, "{shown} opens {to:?}");
        }
    }

    #[test]
    fn a_thread_under_a_direct_message_names_the_conversation() {
        let fake = Arc::new(Fake::console());
        let mut body = serde_json::json!({"id": 500, "title": "T", "state": "open", "posts": []});
        body["direct_in"] = 80.into();
        body["direct_role"] = "design".into();
        body["members"] = serde_json::json!(["owner", "design", "flywheel"]);
        fake.serve("/api/topics/500", body.to_string());
        let rt = opened(&fake, PHONE, 500);
        assert!(
            bar_texts(&rt).contains(&"Design".to_owned()),
            "{:?}",
            bar_texts(&rt)
        );
    }

    /// A reply addressed `all` in a standing topic's message thread: the read's `direct_role`
    /// names the conversation whoever subscribed first, and the place opens it (t-1146).
    #[test]
    fn a_reply_to_a_standing_message_keeps_the_thread_in_its_conversation() {
        let fake = Arc::new(Fake::console());
        let body = serde_json::json!({
            "id": 500, "title": "T", "state": "open", "direct_in": 80, "direct_role": "design",
            "members": ["owner", "flywheel", "design", "surveyor"],
            "posts": [
                {"id": 500, "at": 1, "sender": "owner", "kind": "note", "text": "Look at this"},
                {"id": 501, "at": 2, "sender": "design", "kind": "note", "text": "Seen", "to": "all"},
            ],
        });
        fake.serve("/api/topics/500", body.to_string());
        for size in [PHONE, WIDE] {
            let mut rt = opened(&fake, size, 500);
            let bar = bar_texts(&rt);
            assert!(bar.contains(&"Design".to_owned()), "{size:?}: {bar:?}");
            assert!(!bar.contains(&"General".to_owned()), "{size:?}: {bar:?}");
            crate::ui_tests::tap(&mut rt, "thread-place");
            rt.frame(1.0 / 60.0);
            let to = Place::Role("design".into());
            let opened = read(&mut rt, |st| {
                st.open()
                    .any(|s| matches!(s, Screen::Channel(c) if c.place == to))
            });
            assert!(opened, "the place opens the conversation at {size:?}");
        }
    }

    /// A standing topic read as a thread (from a notification, say): `yardd` names it by its role
    /// and gives `direct_role` with no `direct_in`. A third subscriber or a triage-note root does
    /// not make it General (t-1257).
    #[test]
    fn a_standing_topic_is_its_roles_direct_conversation_not_general() {
        let fake = Arc::new(Fake::console());
        let body = serde_json::json!({
            "id": 80, "title": "design", "place": "Direct", "state": "open", "direct_role": "design",
            "members": ["owner", "design", "surveyor"], "triage_note": true,
            "root_tags": ["surveyor"],
            "posts": [{"id": 81, "at": 2, "sender": "design", "kind": "note", "text": "Filed t-1166"}],
        });
        fake.serve("/api/topics/80", body.to_string());
        for size in [PHONE, WIDE] {
            let mut rt = opened(&fake, size, 80);
            let bar = bar_texts(&rt);
            assert!(bar.contains(&"Design".to_owned()), "{size:?}: {bar:?}");
            assert!(
                !bar.iter().any(|t| t.contains("General")),
                "{size:?}: {bar:?}"
            );
            crate::ui_tests::tap(&mut rt, "thread-place");
            rt.frame(1.0 / 60.0);
            let to = Place::Role("design".into());
            let opened = read(&mut rt, |st| {
                st.open()
                    .any(|s| matches!(s, Screen::Channel(c) if c.place == to))
            });
            assert!(opened, "the place opens the conversation at {size:?}");
        }
    }

    #[test]
    fn expand_covers_the_channel_and_collapse_thread_puts_it_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 10);
        let beside = rect(&rt, "rail");
        assert!(
            beside[0] > rect(&rt, "main")[0] + 300.0,
            "beside the channel: {beside:?}"
        );
        assert!(bar_texts(&rt).contains(&"Expand".to_owned()));
        rt.click("thread-expand");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rect(&rt, "rail")[0],
            rect(&rt, "main")[0],
            "it covers the channel"
        );
        assert!(bar_texts(&rt).contains(&"Collapse thread".to_owned()));
        rt.click("thread-expand");
        rt.frame(1.0 / 60.0);
        assert_eq!(
            rect(&rt, "rail"),
            beside,
            "the channel is back at its width"
        );
        assert!(
            !has(&opened(&fake, PHONE, 10), "thread-expand"),
            "under 900 a thread is alone"
        );
    }

    #[test]
    fn from_900_the_bar_ends_more_expand_close_and_close_closes_the_thread() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 10);
        assert!(has(&rt, "thread-close"), "the bar has no Close");
        assert!(!has(&rt, "back"), "console-api.md lists no Back from 900");
        let more = rect(&rt, "thread-more");
        let expand = rect(&rt, "thread-expand");
        let close = rect(&rt, "thread-close");
        assert!(
            more[0] < expand[0] && expand[0] < close[0],
            "{more:?} {expand:?} {close:?}"
        );
        rt.click("thread-close");
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "thread-bar"), "Close closes the thread");
    }

    /// Under 1096 points the channel and the thread do not fit side by side: the thread covers
    /// the channel already, and the bar still ends ⋯, Expand, Close. Expanded there, it stays
    /// by itself when the window widens, until Collapse thread.
    #[test]
    fn where_the_thread_covers_the_channel_the_bar_still_ends_more_expand_close() {
        let fake = Arc::new(Fake::console());
        for width in [900.0, 1000.0] {
            let mut rt = opened(&fake, (width, 800.0), 10);
            assert_eq!(
                rect(&rt, "rail")[0],
                rect(&rt, "main")[0],
                "it covers at {width}"
            );
            let keys = ["thread-more", "thread-expand", "thread-close"];
            let left = keys.map(|k| rect(&rt, k)[0]);
            assert!(
                left.is_sorted_by(|a, b| a < b),
                "{width}: {keys:?} {left:?}"
            );
            rt.click("thread-expand");
            rt.frame(1.0 / 60.0);
            assert!(bar_texts(&rt).contains(&"Collapse thread".to_owned()));
            rt.set_viewport((1400.0, 800.0), 2.0);
            rt.frame(1.0 / 60.0);
            assert_eq!(
                rect(&rt, "rail")[0],
                rect(&rt, "main")[0],
                "still by itself"
            );
            rt.click("thread-expand");
            rt.frame(1.0 / 60.0);
            assert!(
                rect(&rt, "rail")[0] > rect(&rt, "main")[0],
                "beside the channel"
            );
            rt.click("thread-close");
            rt.frame(1.0 / 60.0);
            assert!(
                !has(&rt, "thread-bar"),
                "Close closes the thread at {width}"
            );
        }
    }

    #[test]
    fn a_direct_threads_bar_has_move_before_more_expand_close() {
        let fake = Arc::new(Fake::console());
        let body = serde_json::json!({
            "id": 500, "title": "T", "state": "open", "direct_in": 80, "direct_role": "design",
            "members": ["owner", "design"], "posts": [],
        });
        fake.serve("/api/topics/500", body.to_string());
        let rt = opened(&fake, WIDE, 500);
        let keys = [
            "thread-move",
            "thread-more",
            "thread-expand",
            "thread-close",
        ];
        let left = keys.map(|k| rect(&rt, k)[0]);
        assert!(left.is_sorted_by(|a, b| a < b), "{keys:?} {left:?}");
    }

    #[test]
    fn escape_closes_a_thread_beside_its_channel() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 10);
        crate::ui_tests::tap(&mut rt, "thread-place");
        rt.frame(1.0 / 60.0);
        assert!(
            has(&rt, "thread-bar"),
            "a thread is open beside its channel"
        );
        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: Default::default(),
        });
        rt.frame(1.0 / 60.0);
        assert!(!has(&rt, "thread-bar"), "Escape closes the thread");
    }

    #[test]
    fn close_closes_an_expanded_thread_and_the_channel_takes_the_window() {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, WIDE, 10);
        crate::ui_tests::tap(&mut rt, "thread-place");
        rt.frame(1.0 / 60.0);
        rt.click("thread-expand");
        rt.frame(1.0 / 60.0);
        crate::ui::icons::assert_glyph(&rt, "thread-close", "Close");
        rt.click("thread-close");
        rt.frame(1.0 / 60.0);
        assert!(
            !has(&rt, "thread-bar") && !has(&rt, "rail"),
            "the thread is closed"
        );
        let (channel, solo) = read(&mut rt, |st| {
            (matches!(st.top(), Screen::Channel(_)), crate::ui::solo(st))
        });
        assert!(channel && !solo, "the channel is on top");
    }

    /// A thread opened by a route keeps the one it replaced for the place; Close does not bring
    /// that one back.
    #[test]
    fn close_does_not_reopen_the_thread_a_route_replaced() {
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/topics/500",
            serde_json::json!({
                "id": 500, "title": "T", "state": "open", "work": "identities", "posts": [],
            })
            .to_string(),
        );
        let mut rt = opened(&fake, WIDE, 10);
        crate::ui_tests::tap(&mut rt, "thread-place");
        rt.frame(1.0 / 60.0);
        rt.update(|st, _| {
            crate::ui::places::route(st, 500, |st| {
                crate::ui::thread::open(st, "http://yard.test".into(), 500, "T".into());
            });
        });
        crate::ui_tests::until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 500 && t.idle()),
        );
        rt.frame(1.0 / 60.0);
        rt.click("thread-close");
        rt.frame(1.0 / 60.0);
        assert!(
            !has(&rt, "thread-bar"),
            "no thread is left beside the channel"
        );
    }
}
