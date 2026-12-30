//! A channel's unread count stays put as it scrolls; an entry is read by opening it or by its
//! foot being on screen for a second; Mark all read (t-833).

use std::sync::Arc;

use rune::Runtime;
use serde_json::{Value, json};

use super::tests::{EVAL, channel, many, opened};
use super::{Channel, Screen, State, load};
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, MAC, PHONE, has, rect, texts, until};

/// 12 threads as `many` makes them, each changed by `f`, in eval on a phone, laid out.
fn eval_with(f: impl Fn(&mut Value)) -> (Arc<Fake>, Runtime<State>) {
    eval_sized(PHONE, f)
}

/// [`eval_with`] in a window of `size`.
fn eval_sized(size: (f32, f32), f: impl Fn(&mut Value)) -> (Arc<Fake>, Runtime<State>) {
    let mut body: Value = serde_json::from_str(&many(12)).unwrap();
    for t in body["topics"].as_array_mut().unwrap() {
        f(t);
    }
    let fake = Arc::new(Fake::console());
    fake.serve(
        EVAL,
        crate::fixtures::topics::page(&body.to_string(), "work=eval"),
    );
    let mut rt = opened(&fake, size, "channel-eval");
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

/// The `POST /api/seen?in=` writes sent, as (url, body).
fn seen_all_sent(fake: &Fake) -> Vec<(String, Vec<u8>)> {
    fake.written()
        .into_iter()
        .filter(|(m, url, _)| *m == Method::Post && url.contains("/api/seen?in="))
        .map(|(_, url, body)| (url, body))
        .collect()
}

/// How many times the newest page of eval has been asked for.
fn newest_asked(fake: &Fake) -> usize {
    fake.asked()
        .iter()
        .filter(|u| u.ends_with("order=started"))
        .count()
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
        c.feet
            .get(&id)
            .is_some_and(|[_, y, _, fh]| y + fh > top && y + fh <= top + h)
    })
}

#[test]
fn the_count_stays_at_every_offset() {
    let (_, mut rt) =
        eval_with(|t| t["unread"] = [2, 6, 11].contains(&t["id"].as_i64().unwrap()).into());
    let mut steps = 0;
    loop {
        assert_eq!(channel(&mut rt, Channel::unseen), vec![2, 6, 11]);
        assert!(
            texts(&rt).contains(&"3 unread threads".to_owned()),
            "{:?}",
            texts(&rt)
        );
        if side(&mut rt, 1) == 0 {
            break;
        }
        scroll_up(&mut rt, 60.0);
        steps += 1;
        assert!(steps < 200, "the top was never reached");
    }
    assert!(
        steps > 2,
        "the list scrolled through several offsets: {steps}"
    );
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
    assert_eq!(
        side(&mut rt, 12),
        1,
        "the only unread entry is below the view"
    );
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
    crate::ui::icons::assert_up_arrow(&mut rt, "new-replies");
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
    let mut page: Value =
        serde_json::from_str(crate::fixtures::recent::serve("/api/recent").unwrap()).unwrap();
    page["topics"][2]["unread"] = true.into();
    page["topics"][2]["last_id"] = 12.into();
    let page = serde_json::from_value(page).unwrap();
    rt.update(|st, _| st.last.keep_recent(KEPT, &page));
    fake.hold_reads("/api/recent");
    assert!(foot_shown(&mut rt, 12));
    assert_eq!(channel(&mut rt, Channel::unseen), vec![12]);
    rt.frame(0.5);
    assert!(seen_sent(&fake).is_empty(), "not before a second");
    rt.frame(0.6);
    until(&mut rt, |_| !seen_sent(&fake).is_empty());
    assert_eq!(
        seen_sent(&fake),
        vec![(
            format!("{KEPT}/api/topics/12/seen"),
            json!({ "post": 12, "mark": 0 })
        )]
    );
    assert!(channel(&mut rt, Channel::unseen).is_empty());
    assert!(!has(&rt, "new-replies"));
    until(&mut rt, |st| st.last.recent_written(KEPT, 12) > 0);
    rt.update(|st, _| crate::ui::recent::open(st));
    until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "unread-12"));
    assert!(
        !has(&rt, "recent-unread-12"),
        "dwell must update the kept Recent row"
    );
    fake.release_reads();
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
    let tall: String = (1..=80).map(|i| format!("Line {i}\n\n")).collect();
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
    assert!(
        channel(&mut rt, |c| c.rects[&11][3]) > h,
        "taller than the view"
    );
    rt.frame(1.5);
    rt.frame(1.0 / 60.0);
    assert!(
        seen_sent(&fake).is_empty(),
        "its foot is below the next entry, off screen"
    );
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
    crate::ui_tests::tap(&mut rt, "replies-12");
    rt.frame(1.0 / 60.0);
    assert_eq!(channel(&mut rt, Channel::unseen).len(), 11);
}

#[test]
fn mark_all_read_clears_the_count_and_the_pill() {
    let (fake, mut rt) = eval_with(|_| {});
    assert!(has(&rt, "new-replies"));
    // Once the console has marked the channel, its next read has no unread thread.
    let mut read: Value = serde_json::from_str(&many(12)).unwrap();
    read["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .for_each(|t| t["unread"] = false.into());
    fake.after_write(
        "POST /api/seen?in=eval",
        EVAL,
        crate::fixtures::topics::page(&read.to_string(), "work=eval"),
    );
    fake.hold_before_write();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.unseen().is_empty()))
    });
    assert!(seen_all_sent(&fake).is_empty(), "the write is held back");
    let released = std::cell::Cell::new(false);
    until(&mut rt, |_| {
        let sent = !seen_all_sent(&fake).is_empty();
        if !released.replace(true) {
            fake.release_before_write();
        }
        sent
    });
    assert_eq!(
        seen_all_sent(&fake),
        vec![(format!("{KEPT}/api/seen?in=eval"), Vec::new())]
    );
    assert!(!has(&rt, "new-replies") && !has(&rt, "mark-all-read"));
}

#[test]
fn mark_all_read_clears_every_unread_mark_before_the_console_answers() {
    let (fake, mut rt) = eval_with(|_| {});
    assert!(has(&rt, "new-replies"));
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        channel(&mut rt, Channel::unseen).is_empty(),
        "rows still unread before the answer"
    );
    assert!(!has(&rt, "new-replies"), "the pill shows before the answer");
    fake.release_writes();
}

/// The unread count of eval's row in the left column.
fn left_count(rt: &mut Runtime<State>) -> u32 {
    let place = channel(rt, |c| c.place.clone());
    let mut n = None;
    rt.update(|st, _| n = crate::ui::home::unread_mut(st, &place).map(|n| *n));
    n.expect("eval has a row in the left column")
}

/// Sets the unread count of eval's row in the left column.
fn set_left_count(rt: &mut Runtime<State>, to: u32) {
    let place = channel(rt, |c| c.place.clone());
    rt.update(move |st, _| *crate::ui::home::unread_mut(st, &place).unwrap() = to);
}

#[test]
fn mark_all_read_clears_the_left_column_at_the_press() {
    let (fake, mut rt) = eval_with(|_| {});
    set_left_count(&mut rt, 12);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    rt.frame(1.0 / 60.0);
    assert_eq!(
        left_count(&mut rt),
        0,
        "the channel's bold and count go at the press"
    );
    fake.release_writes();
}

#[test]
fn a_read_that_lands_before_the_answer_brings_no_mark_back() {
    let (fake, mut rt) = eval_with(|_| {});
    set_left_count(&mut rt, 12);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    // The console has not marked the channel yet: its pages and nav still say every thread is unread.
    let reads = channel(&mut rt, |c| c.reads);
    rt.update(|st, _| load(st, None));
    until(&mut rt, move |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.reads > reads))
    });
    rt.update(|st, _| {
        let place = super::find(st).unwrap().place.clone();
        *crate::ui::home::unread_mut(st, &place).unwrap() = 12;
        super::nav_landed(st);
    });
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        channel(&mut rt, Channel::unseen).is_empty(),
        "a row is unread again"
    );
    assert!(!has(&rt, "new-replies"), "the pill is back");
    assert_eq!(left_count(&mut rt), 0, "the left column is bold again");
    fake.release_writes();
}

/// Serves eval's newest page as `f` changes each of its 12 threads, and reads it now.
fn read_with(fake: &Fake, rt: &mut Runtime<State>, f: impl Fn(&mut Value)) {
    let mut body: Value = serde_json::from_str(&many(12)).unwrap();
    body["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .for_each(f);
    fake.serve(
        EVAL,
        crate::fixtures::topics::page(&body.to_string(), "work=eval"),
    );
    let reads = channel(rt, |c| c.reads);
    rt.update(|st, _| load(st, None));
    until(rt, move |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.reads > reads))
    });
}

#[test]
fn mark_all_read_clears_every_drawn_mark_in_the_frame_of_the_press() {
    let (fake, mut rt) = eval_with(|_| {});
    set_left_count(&mut rt, 12);
    assert!(has(&rt, "new-12") && has(&rt, "unread-pill"));
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    rt.frame(1.0 / 60.0);
    for id in 1..=12 {
        assert!(!has(&rt, &format!("new-{id}")), "the dot of {id} is drawn");
    }
    assert!(!has(&rt, "unread-pill"), "the pill is drawn");
    assert_eq!(left_count(&mut rt), 0, "the left column keeps its count");
    fake.release_writes();
}

#[test]
fn a_read_before_the_answer_hides_the_cleared_threads_whatever_its_count_is() {
    let (fake, mut rt) = eval_with(|_| {});
    set_left_count(&mut rt, 12);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    // Another client read thread 1 meanwhile: the console says 11, and has not marked the rest.
    read_with(&fake, &mut rt, |t| t["unread"] = (t["id"] != 1).into());
    assert!(channel(&mut rt, Channel::unseen).is_empty());
    assert_eq!(channel(&mut rt, |c| c.count), 0);
    // A thread that gained a post meanwhile stays unread, and the left column says one.
    read_with(&fake, &mut rt, |t| {
        if t["id"] == 5 {
            t["last_at"] = (t["last_at"].as_i64().unwrap() + 1).into();
        }
    });
    assert_eq!(channel(&mut rt, Channel::unseen), vec![5]);
    rt.update(|st, _| {
        let place = super::find(st).unwrap().place.clone();
        *crate::ui::home::unread_mut(st, &place).unwrap() = 12;
        super::nav_landed(st);
    });
    assert_eq!(
        left_count(&mut rt),
        1,
        "the left column shows the new unread thread"
    );
    fake.release_writes();
}

#[test]
fn a_page_of_older_threads_read_before_the_press_brings_no_dot_back() {
    let fake = Arc::new(Fake::console());
    let threads = many(35);
    fake.serve(EVAL, crate::fixtures::topics::page(&threads, "work=eval"));
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=6",
        crate::fixtures::topics::page(&threads, "work=eval&before=6"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    rt.update(|st, _| super::top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    assert!(
        channel(&mut rt, Channel::unseen).is_empty(),
        "an older row is unread again"
    );
    fake.release_writes();
}

#[test]
fn a_thread_opened_while_mark_all_read_is_out_stays_read_when_it_fails() {
    let (fake, mut rt) = eval_with(|_| {});
    set_left_count(&mut rt, 12);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    rt.update(|st, _| super::unread::read_one(st, 12));
    fake.answer_writes(500, "{}");
    fake.hold_reads(EVAL);
    fake.release_writes();
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.line.is_some()))
    });
    assert_eq!(channel(&mut rt, Channel::unseen).len(), 11);
    assert!(!channel(&mut rt, Channel::unseen).contains(&12));
    fake.release_reads();
}

#[test]
fn a_failure_after_a_read_saw_the_consoles_count_adds_nothing_to_it() {
    let (fake, mut rt) = eval_with(|_| {});
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    // The console has marked the channel, but its answer is lost.
    read_with(&fake, &mut rt, |t| t["unread"] = false.into());
    fake.answer_writes(500, "{}");
    fake.release_writes();
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.line.is_some()))
    });
    assert_eq!(channel(&mut rt, |c| c.count), 0);
    assert!(channel(&mut rt, Channel::unseen).is_empty());
}

#[test]
fn a_nav_read_out_at_the_answer_does_not_bring_the_left_count_back() {
    let (fake, mut rt) = eval_with(|_| {});
    set_left_count(&mut rt, 12);
    let mut read: Value = serde_json::from_str(&many(12)).unwrap();
    read["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .for_each(|t| t["unread"] = false.into());
    fake.after_write(
        "POST /api/seen?in=eval",
        EVAL,
        crate::fixtures::topics::page(&read.to_string(), "work=eval"),
    );
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.all.is_none()))
    });
    rt.update(|st, _| super::find(st).unwrap().nav_hold = true);
    set_left_count(&mut rt, 12);
    rt.update(|_, _| ());
    rt.update(|st, _| super::nav_landed(st));
    assert_eq!(left_count(&mut rt), 0);
}

#[test]
fn a_failed_mark_all_read_puts_every_mark_back_and_says_why() {
    let (fake, mut rt) = eval_with(|_| {});
    set_left_count(&mut rt, 12);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    assert!(channel(&mut rt, Channel::unseen).is_empty());
    fake.answer_writes(500, "{}");
    fake.release_writes();
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.line.is_some()))
    });
    assert_eq!(
        channel(&mut rt, Channel::unseen).len(),
        12,
        "every row is unread again"
    );
    assert_eq!(channel(&mut rt, |c| c.count), 12);
    assert!(has(&rt, "new-replies"), "the pill is back");
    assert_eq!(left_count(&mut rt), 12, "the left column's count is back");
    let line = channel(&mut rt, |c| c.line.clone().unwrap());
    assert!(line.starts_with("Not sent"), "{line}");
    for _ in 0..5 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        texts(&rt).contains(&line),
        "the line shows: {:?}",
        texts(&rt)
    );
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
    assert_eq!(
        unseen.len(),
        12,
        "the newest are on screen but unread: {unseen:?}"
    );
}

/// Presses `key` as a pointer does, without the settle `rt.click` does first, which pins the
/// list back to its end.
fn press_as_pointer(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(x, y);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn the_step_goes_to_the_oldest_unread_above_the_view_not_one_below_it() {
    let (_, mut rt) =
        eval_with(|t| t["unread"] = [2, 12].contains(&t["id"].as_i64().unwrap()).into());
    let mut steps = 0;
    while side(&mut rt, 12) != 1 {
        scroll_up(&mut rt, 100.0);
        steps += 1;
        assert!(steps < 100, "entry 12 never left the view");
    }
    assert_eq!(side(&mut rt, 2), -1, "the other unread entry is above");
    press_as_pointer(&mut rt, "new-replies");
    assert_eq!(channel(&mut rt, |c| c.stepped), Some(2));
    assert_eq!(side(&mut rt, 2), 0, "scrolled to it");
}

#[test]
fn the_count_covers_older_pages_not_yet_loaded_and_does_not_move_as_they_load() {
    let fake = Arc::new(Fake::console());
    // 35 unread threads: the first page holds the newest 30.
    let threads = many(35);
    fake.serve(EVAL, crate::fixtures::topics::page(&threads, "work=eval"));
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=6",
        crate::fixtures::topics::page(&threads, "work=eval&before=6"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 30);
    assert_eq!(channel(&mut rt, Channel::unread), 35);
    assert!(
        texts(&rt).contains(&"35 unread threads".to_owned()),
        "{:?}",
        texts(&rt)
    );
    // The oldest unread are not loaded: the step goes to the top, which reads their page.
    press_as_pointer(&mut rt, "new-replies");
    until(&mut rt, |_| {
        fake.asked().iter().any(|u| u.ends_with("before=6"))
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    assert_eq!(
        channel(&mut rt, Channel::unread),
        35,
        "the count did not move as the page loaded"
    );
    assert!(
        texts(&rt).contains(&"35 unread threads".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn a_failed_tell_leaves_the_thread_unread_and_the_count_and_pill_stay() {
    let (fake, mut rt) = eval_with(|t| {
        t["unread"] = (t["id"] == 12).into();
        if t["id"] == 12 {
            t["replies"] = 0.into();
        }
    });
    fake.answer_writes(500, "{}");
    rt.frame(1.1);
    until(&mut rt, |_| !seen_sent(&fake).is_empty());
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.unseen() == vec![12]))
    });
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "new-replies"));
}

#[test]
fn mark_all_read_keeps_a_thread_that_gained_a_post_before_its_answer() {
    let (fake, mut rt) = eval_with(|_| {});
    let page = |all: bool| {
        let mut body: Value = serde_json::from_str(&many(12)).unwrap();
        for t in body["topics"].as_array_mut().unwrap() {
            if t["id"] == 12 {
                t["last_at"] = (t["last_at"].as_i64().unwrap() + 60_000).into();
            }
            t["unread"] = (all || t["id"] == 12).into();
        }
        crate::fixtures::topics::page(&body.to_string(), "work=eval")
    };
    // Once the console has marked everything, only the thread that gained a post is unread.
    fake.after_write("POST /api/seen?in=eval", EVAL, page(false));
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    // A refresh lands before the answer: thread 12 has a newer post, and is unread.
    fake.serve(EVAL, page(true));
    rt.update(|st, _| load(st, None));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.iter().any(|r| r.id == 12 && r.last_at % 1000 == 0 && r.last_at != c.rows[0].last_at)))
    });
    fake.hold_reads(EVAL);
    fake.release_writes();
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.unseen().len() < 12))
    });
    assert_eq!(
        channel(&mut rt, Channel::unseen),
        vec![12],
        "the thread with the new post stays unread"
    );
    // The count is the console's once the read after the answer lands.
    fake.serve(EVAL, page(false));
    fake.release_reads();
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.count == 1))
    });
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn one_press_reaches_the_oldest_unread_across_several_older_pages() {
    let fake = Arc::new(Fake::console());
    // 70 unread threads: pages of 41..70, 11..40 and 1..10.
    let threads = many(70);
    fake.serve(EVAL, crate::fixtures::topics::page(&threads, "work=eval"));
    for before in [41, 11] {
        fake.serve(
            &format!("{EVAL}&before={before}"),
            crate::fixtures::topics::page(&threads, &format!("work=eval&before={before}")),
        );
    }
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        channel(&mut rt, |c| (c.rows.len(), c.count, c.oldest)),
        (30, 70, Some(1))
    );
    press_as_pointer(&mut rt, "new-replies");
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.stepped == Some(1)))
    });
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        channel(&mut rt, |c| c.rows.len()),
        70,
        "every older page was read"
    );
    assert_eq!(
        channel(&mut rt, Channel::unread),
        70,
        "the count did not move"
    );
    assert_eq!(side(&mut rt, 1), 0, "scrolled to the oldest unread");
}

#[test]
fn mark_all_read_keeps_an_unread_thread_on_a_page_not_loaded_when_a_refresh_lands_first() {
    let fake = Arc::new(Fake::console());
    // 35 unread threads: the first page holds 6..35, and 1..5 are not loaded.
    let all = many(35);
    fake.serve(EVAL, crate::fixtures::topics::page(&all, "work=eval"));
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(channel(&mut rt, Channel::unread), 35);
    // What the console holds once it has marked the channel, but for thread 3, which gained a post.
    let mut after: Value = serde_json::from_str(&all).unwrap();
    for t in after["topics"].as_array_mut().unwrap() {
        t["unread"] = (t["id"] == 3).into();
    }
    let after = crate::fixtures::topics::page(&after.to_string(), "work=eval");
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    // A refresh lands before the answer, and says thread 3 is unread.
    fake.serve(EVAL, after);
    rt.update(|st, _| load(st, None));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.count == 1 && c.oldest == Some(3)))
    });
    // The answer comes, and the read after it is held back.
    let before = newest_asked(&fake);
    fake.hold_reads(EVAL);
    fake.release_writes();
    until(&mut rt, |_| newest_asked(&fake) > before);
    assert_eq!(
        channel(&mut rt, |c| (c.count, c.oldest)),
        (1, Some(3)),
        "the answer did not erase it"
    );
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
    fake.release_reads();
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(channel(&mut rt, |c| (c.count, c.oldest)), (1, Some(3)));
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn mark_all_read_does_not_hide_a_new_reply_when_a_refresh_leaves_stale_rows_behind() {
    let fake = Arc::new(Fake::console());
    // 35 unread threads, all loaded: the newest page holds 6..35, an older one 1..5.
    let all = many(35);
    fake.serve(EVAL, crate::fixtures::topics::page(&all, "work=eval"));
    fake.serve(
        &format!("{EVAL}&before=6"),
        crate::fixtures::topics::page(&all, "work=eval&before=6"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    rt.update(|st, _| load(st, Some(6)));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    // What the console holds once it has marked the channel, but for thread 35, which gained a reply.
    let mut after: Value = serde_json::from_str(&all).unwrap();
    for t in after["topics"].as_array_mut().unwrap() {
        t["unread"] = (t["id"] == 35).into();
        if t["id"] == 35 {
            t["last_at"] = (t["last_at"].as_i64().unwrap() + 1).into();
        }
    }
    let after = crate::fixtures::topics::page(&after.to_string(), "work=eval");
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    // A refresh lands before the answer: rows 1..5 are not on its page, and stay as they were.
    fake.serve(EVAL, after);
    rt.update(|st, _| load(st, None));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.count == 1 && c.oldest == Some(35)))
    });
    let before = newest_asked(&fake);
    fake.hold_reads(EVAL);
    fake.release_writes();
    until(&mut rt, |_| newest_asked(&fake) > before);
    assert_eq!(
        channel(&mut rt, |c| (c.count, c.oldest)),
        (1, Some(35)),
        "not taken twice from the count"
    );
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
    fake.release_reads();
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(channel(&mut rt, |c| (c.count, c.oldest)), (1, Some(35)));
}

#[test]
fn a_failed_tell_is_undone_though_a_refresh_landed_that_leaves_the_thread_behind() {
    let (fake, mut rt) = eval_with(|t| {
        t["unread"] = (t["id"] == 12).into();
        if t["id"] == 12 {
            t["replies"] = 0.into();
        }
    });
    fake.hold_writes();
    rt.frame(1.1);
    until(&mut rt, |_| !seen_sent(&fake).is_empty());
    assert_eq!(
        channel(&mut rt, Channel::unread),
        0,
        "read at once, before the answer"
    );
    // A refresh lands whose page starts after thread 12: it keeps the row as it is, and says the
    // console still counts it.
    let mut newer: Value = serde_json::from_str(&many(13)).unwrap();
    let thread = newer["topics"][12].clone();
    let mut thread = thread;
    thread["unread"] = false.into();
    newer = json!({"topics": [thread], "next_before": null, "unread": {"count": 1, "oldest": 12}});
    fake.serve(EVAL, newer.to_string());
    rt.update(|st, _| load(st, None));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.count == 1 && c.unseen().is_empty()))
    });
    fake.answer_writes(500, "{}");
    fake.release_writes();
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.unseen() == vec![12]))
    });
    assert_eq!(
        channel(&mut rt, Channel::unread),
        1,
        "the console's count, not counted twice"
    );
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn a_failed_tell_is_undone_though_a_refresh_started_and_failed_meanwhile() {
    let (fake, mut rt) = eval_with(|t| {
        t["unread"] = (t["id"] == 12).into();
        if t["id"] == 12 {
            t["replies"] = 0.into();
        }
    });
    fake.hold_writes();
    rt.frame(1.1);
    until(&mut rt, |_| !seen_sent(&fake).is_empty());
    assert_eq!(
        channel(&mut rt, Channel::unread),
        0,
        "read at once, before the answer"
    );
    // A refresh starts and fails: it says nothing about thread 12.
    fake.serve(EVAL, "not a page");
    let before = newest_asked(&fake);
    rt.update(|st, _| load(st, None));
    until(&mut rt, |_| newest_asked(&fake) > before);
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
    });
    fake.answer_writes(500, "{}");
    fake.release_writes();
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.count == 1))
    });
    assert_eq!(channel(&mut rt, Channel::unseen), vec![12]);
    assert!(
        texts(&rt).contains(&"1 unread thread".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn the_pill_floats_at_the_top_of_the_channel_centred_and_lets_presses_through() {
    let (fake, mut rt) = eval_with(|t| {
        t["root_more"] = true.into();
        t["unread"] = (t["id"] == 12).into();
    });
    let pill = rect(&rt, "unread-pill");
    let list = channel(&mut rt, |c| c.view.unwrap());
    let foot = rect(&rt, "phone-box");
    assert!(
        (pill[1] - list[1]).abs() < 12.0,
        "at the top of the list: {pill:?} {list:?}"
    );
    assert!(
        pill[1] + pill[3] < foot[1],
        "not in the foot: {pill:?} {foot:?}"
    );
    assert!(
        list[1] + list[3] <= foot[1] + 1.0,
        "the list ends above the box: {list:?} {foot:?}"
    );
    let (a, b) = (rect(&rt, "new-replies"), rect(&rt, "mark-all-read"));
    let (left, right) = (a[0], b[0] + b[2]);
    let page = rect(&rt, "channel");
    assert!(
        ((left + right) / 2.0 - (page[0] + page[2] / 2.0)).abs() < 2.0,
        "{a:?} {b:?} {page:?}"
    );
    // Bring a Show more button under the strip, to the left of its own buttons.
    let mut target = None;
    for _ in 0..200 {
        for id in 1..=12 {
            if let Some(e) = crate::ui_tests::element(&rt, &format!("more-{id}")) {
                let [x, y, w, h] = e.visible;
                let px = x + 3.0;
                let top = y.max(pill[1] + 2.0);
                let bottom = (y + h).min(pill[1] + pill[3] - 2.0);
                if w > 3.0 && bottom - top > 8.0 && px < a[0] - 8.0 {
                    target = Some((id, px, (top + bottom) / 2.0));
                    break;
                }
            }
        }
        if target.is_some() {
            break;
        }
        scroll_up(&mut rt, 5.0);
    }
    let (id, x, mid) = target.expect("a Show more button reaches the strip beside its buttons");
    fake.serve(
        &format!("/api/topics/{id}"),
        include_str!("../../../yard/console/fixtures/threads/90.json"),
    );
    rt.pointer_move(x, mid);
    rt.pointer_down(x, mid);
    rt.pointer_up(x, mid);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        channel(&mut rt, move |c| c.whole.contains_key(&id)),
        "Show more received the press: id={id}, x={x}, y={mid}, button={:?}, pill={pill:?}, a={a:?}, asked={:?}",
        crate::ui_tests::element(&rt, &format!("more-{id}")).map(|e| e.visible),
        fake.asked()
    );
}

/// The font weight the left column draws eval's name in: the longest text inside its row.
fn left_name_weight(rt: &Runtime<State>) -> f32 {
    let [x, y, w, h] = rect(rt, "channel-eval");
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .filter(|e| {
            !e.exiting
                && e.rect[0] >= x
                && e.rect[1] >= y
                && e.rect[0] + e.rect[2] <= x + w + 0.5
                && e.rect[1] + e.rect[3] <= y + h + 0.5
        })
        .filter_map(|e| Some((e.text?, e.text_style?.weight)))
        .max_by_key(|(t, _)| t.len())
        .expect("the row draws its name")
        .1
}

#[test]
fn every_mark_is_gone_from_the_channel_and_the_left_column_in_the_frame_of_the_press() {
    let fake = Arc::new(Fake::console());
    fake.serve(EVAL, crate::fixtures::topics::page(&many(12), "work=eval"));
    let mut rt = opened(&fake, MAC, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    set_left_count(&mut rt, 12);
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).contains(&"12".to_owned()),
        "the count is drawn: {:?}",
        texts(&rt)
    );
    assert!(
        has(&rt, "new-12") && has(&rt, "unread-pill"),
        "the dots and the pill are drawn"
    );
    let bold = left_name_weight(&rt);
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    rt.frame(1.0 / 60.0);
    for id in 1..=12 {
        assert!(!has(&rt, &format!("new-{id}")), "the dot of {id} is drawn");
    }
    assert!(!has(&rt, "unread-pill"), "the pill is drawn");
    assert!(
        !texts(&rt).contains(&"12".to_owned()),
        "the count is still drawn: {:?}",
        texts(&rt)
    );
    assert!(left_name_weight(&rt) < bold, "the name is still bold");
    fake.release_writes();
}

#[test]
fn an_older_thread_that_gained_a_post_before_the_press_read_stays_unread() {
    let fake = Arc::new(Fake::console());
    let threads = many(35);
    fake.serve(EVAL, crate::fixtures::topics::page(&threads, "work=eval"));
    let mut older: Value = serde_json::from_str(&threads).unwrap();
    for t in older["topics"].as_array_mut().unwrap() {
        if t["id"] == 3 {
            t["last_at"] = (t["last_at"].as_i64().unwrap() + 1_000_000_000).into();
        }
    }
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=6",
        crate::fixtures::topics::page(&older.to_string(), "work=eval&before=6"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    fake.hold_writes();
    crate::ui_tests::tap(&mut rt, "mark-all-read");
    until(&mut rt, |_| !seen_all_sent(&fake).is_empty());
    rt.update(|st, _| super::top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    assert_eq!(channel(&mut rt, Channel::unseen), vec![3]);
    fake.release_writes();
}

#[test]
fn a_marked_thread_with_no_reply_stays_marked_after_its_channel_is_scrolled_past() {
    let (fake, mut rt) = eval_with(|t| {
        t["unread"] = (t["id"] == 12).into();
        if t["id"] == 12 {
            t["replies"] = 0.into();
            t["marked"] = true.into();
        }
    });
    assert!(foot_shown(&mut rt, 12));
    rt.frame(1.1);
    rt.frame(1.0 / 60.0);
    scroll_up(&mut rt, 600.0);
    rt.frame(2.0);
    assert!(seen_sent(&fake).is_empty(), "{:?}", seen_sent(&fake));
    assert_eq!(channel(&mut rt, Channel::unseen), vec![12]);
    assert!(has(&rt, "new-replies"));
}

#[test]
fn the_fold_shows_a_mark_alone_as_the_sign_and_keeps_new_replies_as_they_are() {
    let (_, rt) = eval_with(|t| {
        let id = t["id"].as_i64().unwrap();
        t["unread"] = (id >= 11).into();
        t["marked"] = (id >= 11).into();
        t["replies"] = (if id == 11 { 2 } else { 0 }).into();
    });
    let label = |key: &str| crate::ui_tests::element(&rt, key).and_then(|e| e.accessible_name);
    assert_eq!(
        label("replies-12").as_deref(),
        Some("Open thread, Unread"),
        "a mark alone"
    );
    assert!(has(&rt, "replies-12"), "a marked thread has a bubble");
    assert!(has(&rt, "replies-11") && has(&rt, "new-11"));
    assert!(
        texts(&rt).contains(&"2 replies".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

/// Opens the menu of what is drawn at `key`: a long press on a phone, a right click on the Mac.
fn row_menu(rt: &mut Runtime<State>, key: &str, phone: bool) {
    let [x, y, w, h] = rect(rt, key);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    if phone {
        rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
        for _ in 0..45 {
            rt.frame(1.0 / 60.0);
        }
        rt.touch(1, rune::TouchPhase::Ended, x, y, 0.8);
    } else {
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
    }
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_channel_rows_menu_marks_its_thread_unread_and_read() {
    for size in [PHONE, MAC] {
        let change = |t: &mut Value| {
            t["unread"] = (t["id"] == 11).into();
            t["last_id"] = (t["id"].as_i64().unwrap() + 500).into();
        };
        let (fake, mut rt) = eval_sized(size, change);
        let mut marked: Value = serde_json::from_str(&many(12)).unwrap();
        for t in marked["topics"].as_array_mut().unwrap() {
            change(t);
            if t["id"] == 12 {
                t["unread"] = true.into();
                t["marked"] = true.into();
                t["replies"] = 0.into();
            }
        }
        fake.after_write(
            "POST /api/topics/12/unread",
            EVAL,
            crate::fixtures::topics::page(&marked.to_string(), "work=eval"),
        );
        row_menu(&mut rt, "acts-entry-12-row", size == PHONE);
        assert!(
            has(&rt, "menu-unread") && !has(&rt, "menu-read"),
            "{:?}",
            texts(&rt)
        );
        crate::ui_tests::tap(&mut rt, "menu-unread");
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| {
                matches!(s, Screen::Channel(c) if c.rows.iter().any(|r| r.id == 12 && r.marked))
            })
        });
        assert!(
            fake.written()
                .iter()
                .any(|(_, url, _)| url.ends_with("/api/topics/12/unread"))
        );
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        assert!(has(&rt, "new-12"), "the row shows unread");
        // Thread 11 is unread by its posts.
        row_menu(&mut rt, "acts-entry-11-row", size == PHONE);
        assert!(
            has(&rt, "menu-read") && !has(&rt, "menu-unread"),
            "{:?}",
            texts(&rt)
        );
        crate::ui_tests::tap(&mut rt, "menu-read");
        until(&mut rt, |_| {
            seen_sent(&fake)
                .iter()
                .any(|(url, _)| url.ends_with("/11/seen"))
        });
        let told = seen_sent(&fake);
        assert!(
            told.contains(&(format!("{KEPT}/api/topics/11/seen"), json!({"post": 511}))),
            "{told:?}"
        );
    }
}
