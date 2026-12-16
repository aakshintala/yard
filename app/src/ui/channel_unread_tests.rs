//! A channel's unread count stays put as it scrolls; an entry is read by opening it or by its
//! foot being on screen for a second; Mark all read (t-833).

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::tests::{EVAL, channel, many, opened};
use super::{Channel, Screen, State};
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, PHONE, has, rect, texts, until};

/// 12 threads as `many` makes them, each changed by `f`, in eval on a phone, laid out.
fn eval_with(f: impl Fn(&mut Value)) -> (Arc<Fake>, Runtime<State>) {
    let mut body: Value = serde_json::from_str(&many(12)).unwrap();
    for t in body["topics"].as_array_mut().unwrap() {
        f(t);
    }
    let fake = Arc::new(Fake::console());
    fake.serve(EVAL, crate::fixtures::topics::page(&body.to_string(), "work=eval"));
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    (fake, rt)
}

/// The `POST /api/topics/{id}/seen` writes sent, as (thread, body).
fn seen_sent(fake: &Fake) -> Vec<(String, Value)> {
    fake.written()
        .into_iter()
        .filter(|(m, url, _)| *m == Method::Json && url.ends_with("/seen"))
        .map(|(_, url, body)| (url, serde_json::from_slice(&body).unwrap()))
        .collect()
}

/// Scrolls the list up by `dy` and lets it settle.
fn scroll_up(rt: &mut Runtime<State>, dy: f32) {
    rt.wheel(195.0, 400.0, dy);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
}

/// Where entry `id` is against the list's viewport: -1 wholly above, 1 wholly below, else 0.
fn side(rt: &mut Runtime<State>, id: u64) -> i8 {
    channel(rt, move |c| {
        let [_, top, _, h] = c.view.unwrap();
        let [_, y, _, rh] = c.rects[&id];
        if y + rh <= top {
            -1
        } else if y >= top + h {
            1
        } else {
            0
        }
    })
}

/// Whether the foot of entry `id` is on screen.
fn foot_shown(rt: &mut Runtime<State>, id: u64) -> bool {
    channel(rt, move |c| {
        let [_, top, _, h] = c.view.unwrap();
        c.feet.get(&id).is_some_and(|[_, y, _, fh]| y + fh > top && y + fh <= top + h)
    })
}

#[test]
fn the_count_stays_at_every_offset() {
    let (_, mut rt) = eval_with(|t| t["unread"] = [2, 6, 11].contains(&t["id"].as_i64().unwrap()).into());
    let mut steps = 0;
    loop {
        assert_eq!(channel(&mut rt, Channel::unseen), vec![2, 6, 11]);
        assert!(texts(&rt).contains(&"3 threads with new replies".to_owned()), "{:?}", texts(&rt));
        if side(&mut rt, 1) == 0 {
            break;
        }
        scroll_up(&mut rt, 60.0);
        steps += 1;
        assert!(steps < 200, "the top was never reached");
    }
    assert!(steps > 2, "the list scrolled through several offsets: {steps}");
}

#[test]
fn the_pill_stays_while_the_only_unread_entry_is_below_the_view_and_steps_to_it() {
    let (_, mut rt) = eval_with(|t| t["unread"] = (t["id"] == 12).into());
    for _ in 0..20 {
        if !(side(&mut rt, 12) != 1) {
            break;
        }
        scroll_up(&mut rt, 300.0);
    }
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(side(&mut rt, 12), 1, "the only unread entry is below the view");
    assert!(texts(&rt).contains(&"1 thread with new replies".to_owned()), "{:?}", texts(&rt));
    // Not `rt.click`: its settle pins the list back to its end before the press.
    let [x, y, w, h] = rect(&rt, "new-replies");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(channel(&mut rt, |c| c.stepped), Some(12));
    assert_eq!(side(&mut rt, 12), 0, "scrolled to it");
}

#[test]
fn a_thread_with_no_reply_is_read_after_its_foot_is_on_screen_for_a_second() {
    let (fake, mut rt) = eval_with(|t| {
        t["unread"] = (t["id"] == 12).into();
        if t["id"] == 12 {
            t["replies"] = 0.into();
        }
    });
    assert!(foot_shown(&mut rt, 12));
    assert_eq!(channel(&mut rt, Channel::unseen), vec![12]);
    rt.frame(0.5);
    assert!(seen_sent(&fake).is_empty(), "not before a second");
    rt.frame(0.6);
    until(&mut rt, |_| !seen_sent(&fake).is_empty());
    assert_eq!(
        seen_sent(&fake),
        vec![(format!("{KEPT}/api/topics/12/seen"), json!({ "post": 12 }))]
    );
    assert!(channel(&mut rt, Channel::unseen).is_empty());
    assert!(!has(&rt, "new-replies"));
}

#[test]
fn a_thread_with_no_reply_on_screen_for_less_than_a_second_stays_unread() {
    let (fake, mut rt) = eval_with(|t| {
        t["unread"] = (t["id"] == 12).into();
        if t["id"] == 12 {
            t["replies"] = 0.into();
        }
    });
    rt.frame(0.5);
    for _ in 0..20 {
        if !(foot_shown(&mut rt, 12)) {
            break;
        }
        scroll_up(&mut rt, 300.0);
    }
    rt.frame(2.0);
    rt.frame(1.0 / 60.0);
    assert!(seen_sent(&fake).is_empty(), "{:?}", seen_sent(&fake));
    assert_eq!(channel(&mut rt, Channel::unseen), vec![12]);
}

#[test]
fn a_cut_thread_with_no_reply_is_read_once_show_more_is_on_screen_for_a_second() {
    let (fake, mut rt) = eval_with(|t| {
        t["unread"] = (t["id"] == 12).into();
        if t["id"] == 12 {
            t["replies"] = 0.into();
            t["root_more"] = true.into();
        }
    });
    let more = rect(&rt, "more-12");
    let foot = channel(&mut rt, |c| c.feet[&12]);
    assert_eq!(foot, more, "the foot is Show more");
    rt.frame(1.1);
    until(&mut rt, |_| !seen_sent(&fake).is_empty());
    assert_eq!(seen_sent(&fake)[0].0, format!("{KEPT}/api/topics/12/seen"));
}

#[test]
fn an_entry_taller_than_the_view_is_read_once_its_foot_has_shown_for_a_second() {
    let tall: String = (1..=80).map(|i| format!("Line {i}\n")).collect();
    let (fake, mut rt) = eval_with(move |t| {
        let id = t["id"].as_i64().unwrap();
        t["unread"] = (id == 11).into();
        if id >= 11 {
            t["root_text"] = tall.clone().into();
        }
        if id == 11 {
            t["replies"] = 0.into();
        }
    });
    let h = channel(&mut rt, |c| c.view.unwrap()[3]);
    assert!(channel(&mut rt, |c| c.rects[&11][3]) > h, "taller than the view");
    rt.frame(1.5);
    rt.frame(1.0 / 60.0);
    assert!(seen_sent(&fake).is_empty(), "its foot is below the next entry, off screen");
    let mut steps = 0;
    while !foot_shown(&mut rt, 11) {
        scroll_up(&mut rt, 150.0);
        steps += 1;
        assert!(steps < 100, "its foot never showed");
    }
    rt.frame(1.1);
    until(&mut rt, |_| !seen_sent(&fake).is_empty());
    assert_eq!(seen_sent(&fake)[0].0, format!("{KEPT}/api/topics/11/seen"));
}

#[test]
fn opening_a_thread_drops_the_count_by_one() {
    let (_, mut rt) = eval_with(|_| {});
    assert_eq!(channel(&mut rt, Channel::unseen).len(), 12);
    rt.click("entry-12");
    rt.frame(1.0 / 60.0);
    assert_eq!(channel(&mut rt, Channel::unseen).len(), 11);
}

#[test]
fn mark_all_read_clears_the_count_and_the_pill() {
    let (fake, mut rt) = eval_with(|_| {});
    assert!(has(&rt, "new-replies"));
    rt.click("mark-all-read");
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.unseen().is_empty()))
    });
    let posted: Vec<String> = fake
        .written()
        .into_iter()
        .filter(|(m, _, _)| *m == Method::Post)
        .map(|(_, url, _)| url)
        .collect();
    assert_eq!(posted, vec![format!("{KEPT}/api/seen?in=eval")]);
    assert!(!has(&rt, "new-replies") && !has(&rt, "mark-all-read"));
}

#[test]
fn the_count_is_every_unread_thread_whatever_is_on_screen() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/topics?work=eval&state=any&order=started",
        crate::fixtures::topics::page(&many(12), "work=eval"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let unseen = channel(&mut rt, Channel::unseen);
    assert_eq!(unseen.len(), 12, "the newest are on screen but unread: {unseen:?}");
}
