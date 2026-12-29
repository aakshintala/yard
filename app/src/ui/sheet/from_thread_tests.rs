//! A role's sheet opened from a thread's list of subscribers (console-api.md, A role's sheet,
//! "Opening and closing"): where it is drawn, what closes it, and what each way out shows.

use std::sync::Arc;

use rune::{Key, Runtime};
use serde_json::json;

use super::tests::{back, direct_page, open_from_name, press, standing_list, talked, thread_read};
use super::*;
use crate::fixtures::Fake;
use crate::ui::{channel, thread};
use crate::ui_tests::{
    KEPT, PHONE, WIDE, has, home_settled, kept, on_screen, press as send_key, read, rect, runtime,
    tap, texts, until,
};

/// A Mac window under 900 points.
const NARROW: (f32, f32) = (800.0, 720.0);
/// The narrowest window whose thread is in the right pane, where it covers the channel.
const COVERED: (f32, f32) = (900.0, 720.0);
/// Flywheel's line among thread 10's subscribers.
const FLYWHEEL: &str = "thread-subscriber-4";

fn frames(rt: &mut Runtime<State>) {
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
}

/// Home, read, then the place Home lists as `key`, read.
fn at(fake: &Arc<Fake>, size: (f32, f32), key: &str) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    go(&mut rt, key);
    rt
}

fn go(rt: &mut Runtime<State>, key: &str) {
    tap(rt, key);
    rt.frame(1.0 / 60.0);
    until(rt, |st| {
        st.open()
            .any(|s| matches!(s, Screen::Channel(c) if matches!(c.read, channel::Read::Ready)))
    });
    frames(rt);
}

/// Opens thread `id` over what is on screen, and waits for its read.
fn open_thread(rt: &mut Runtime<State>, id: u64) {
    rt.update(move |st, _| thread::open(st, KEPT.into(), id, "Opened".into()));
    until(rt, thread_read(id));
    frames(rt);
}

/// Opens the list of subscribers, or the ⋯ that holds them under 900 points.
fn list(rt: &mut Runtime<State>) {
    let wide = has(rt, "thread-subscribers");
    tap(
        rt,
        if wide {
            "thread-subscribers"
        } else {
            "thread-more"
        },
    );
    frames(rt);
}

/// Presses `line` of the list and waits for the sheet's read.
fn follow(rt: &mut Runtime<State>, line: &str) {
    list(rt);
    press(rt, line);
    until(rt, settled);
    frames(rt);
    assert!(!has(rt, line), "the list closed");
}

/// The role whose sheet is on top.
fn on_top(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| match st.top() {
        Screen::Sheet(s) => Some(s.role.clone()),
        _ => None,
    })
}

/// The open thread on top.
fn thread_on_top(rt: &mut Runtime<State>) -> Option<u64> {
    read(rt, |st| match st.top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    })
}

/// How many sheets the app holds, on the stack or off it.
fn held(rt: &mut Runtime<State>) -> usize {
    read(rt, |st| {
        st.screens
            .iter()
            .filter(|(_, s)| matches!(s, Screen::Sheet(_)))
            .count()
    })
}

/// The place in the main column, or on top of the stack under 900 points.
fn main_place(rt: &mut Runtime<State>) -> Option<Place> {
    read(rt, |st| match crate::ui::layout::main_screen(st) {
        Screen::Channel(c) => Some(c.place.clone()),
        _ => None,
    })
}

fn role(name: &str) -> Place {
    Place::Role(name.into())
}

/// The texts in the thread's posts and where they are.
fn posts(rt: &mut Runtime<State>) -> Vec<(String, [f32; 4])> {
    // Off the posts, one of which would show its reactions.
    rt.pointer_move(1.0, 1.0);
    frames(rt);
    let [x, y, w, h] = rect(rt, "thread-posts");
    on_screen(rt)
        .into_iter()
        .filter_map(|e| Some((e.text?, e.rect)))
        .filter(|(t, r)| !t.is_empty() && r[0] >= x && r[0] < x + w && r[1] >= y && r[1] < y + h)
        .collect()
}

/// Scrolls the thread up from its foot and types a draft. Returns what shows.
fn scrolled_with_a_draft(rt: &mut Runtime<State>) -> Vec<(String, [f32; 4])> {
    tap(rt, "reply");
    rt.frame(1.0 / 60.0);
    for c in "half a".chars() {
        send_key(rt, Key::Text(c.to_string()));
    }
    frames(rt);
    let foot = posts(rt);
    let [x, y, w, h] = rect(rt, "thread-posts");
    rt.wheel(x + w / 2.0, y + h / 2.0, 260.0);
    frames(rt);
    let up = posts(rt);
    assert_ne!(foot, up, "the thread scrolls");
    up
}

fn draft(rt: &mut Runtime<State>) -> String {
    read(rt, |st| match st.top() {
        Screen::Thread(t) => t.draft.text.clone(),
        _ => panic!("no thread on top"),
    })
}

#[test]
fn from_900_points_the_sheet_takes_the_threads_place_and_each_way_out_shows_the_thread_as_it_was() {
    let fake = Arc::new(Fake::console());
    for size in [WIDE, COVERED] {
        let mut rt = at(&fake, size, "channel-general");
        open_thread(&mut rt, 10);
        let was = scrolled_with_a_draft(&mut rt);
        let bar = rect(&rt, "thread-bar");
        let main = main_place(&mut rt);
        let rows = has(&rt, "channel-list");
        for way in ["close", "escape", "back"] {
            follow(&mut rt, FLYWHEEL);
            assert_eq!(on_top(&mut rt).as_deref(), Some("flywheel"), "{size:?}");
            assert!(
                !has(&rt, "thread-posts"),
                "the sheet is in the thread's place"
            );
            let list = rect(&rt, "sheet-list");
            assert_eq!(
                (list[0], list[2]),
                (bar[0], bar[2]),
                "{size:?}: the thread's width"
            );
            assert!(texts(&rt).iter().any(|t| t == "About"));
            assert_eq!(main_place(&mut rt), main, "the main column stays");
            assert_eq!(has(&rt, "channel-list"), rows);
            match way {
                "close" => press(&mut rt, "sheet-close"),
                "escape" => send_key(&mut rt, Key::Escape),
                _ => back(&mut rt),
            }
            frames(&mut rt);
            assert_eq!(thread_on_top(&mut rt), Some(10), "{size:?} {way}");
            assert_eq!(posts(&mut rt), was, "{size:?} {way}: scrolled where it was");
            assert_eq!(draft(&mut rt), "half a");
            assert_eq!(held(&mut rt), 0, "the closed sheet is gone");
        }
    }
}

#[test]
fn a_picture_opened_from_the_sheet_leaves_the_thread_scrolled_where_it_was() {
    let fake = Arc::new(Fake::console());
    for size in [WIDE, PHONE] {
        let mut rt = at(&fake, size, "channel-general");
        open_thread(&mut rt, 10);
        let was = scrolled_with_a_draft(&mut rt);
        follow(&mut rt, FLYWHEEL);
        rt.update(|st, _| crate::ui::image::face::open(st, "flywheel", "0f0f"));
        frames(&mut rt);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Image(_))));
        back(&mut rt);
        frames(&mut rt);
        assert_eq!(on_top(&mut rt).as_deref(), Some("flywheel"), "{size:?}");
        back(&mut rt);
        frames(&mut rt);
        assert_eq!(thread_on_top(&mut rt), Some(10), "{size:?}");
        assert_eq!(posts(&mut rt), was, "{size:?}");
        assert_eq!(draft(&mut rt), "half a");
    }
}

#[test]
fn an_expanded_threads_sheet_is_as_wide_as_it_and_closing_it_shows_the_thread_expanded() {
    let fake = Arc::new(Fake::console());
    let mut rt = at(&fake, WIDE, "channel-general");
    open_thread(&mut rt, 10);
    let beside = rect(&rt, "thread-bar");
    press(&mut rt, "thread-expand");
    frames(&mut rt);
    let wide = rect(&rt, "thread-bar");
    assert!(wide[2] > beside[2]);
    follow(&mut rt, FLYWHEEL);
    let list = rect(&rt, "sheet-list");
    assert_eq!((list[0], list[2]), (wide[0], wide[2]));
    assert!(
        read(&mut rt, crate::ui::rail_covers),
        "the channel is still covered"
    );
    press(&mut rt, "sheet-close");
    frames(&mut rt);
    assert_eq!(rect(&rt, "thread-bar"), wide);
}

#[test]
fn reopening_a_thread_from_its_covered_sheet_loads() {
    let fake = Arc::new(Fake::console());
    let mut rt = at(&fake, PHONE, "channel-general");
    open_thread(&mut rt, 10);
    follow(&mut rt, FLYWHEEL);
    rt.update(|st, _| {
        crate::ui::places::route(st, 10, |st| {
            thread::open(st, KEPT.into(), 10, "Opened again".into())
        })
    });
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_))),
    );
}

#[test]
fn under_900_points_the_sheet_is_over_the_thread_and_back_returns_to_it() {
    let fake = Arc::new(Fake::console());
    for size in [PHONE, NARROW] {
        let mut rt = at(&fake, size, "channel-general");
        open_thread(&mut rt, 10);
        let was = scrolled_with_a_draft(&mut rt);
        follow(&mut rt, FLYWHEEL);
        assert_eq!(on_top(&mut rt).as_deref(), Some("flywheel"), "{size:?}");
        assert!(!has(&rt, "thread-posts"));
        back(&mut rt);
        assert_eq!(thread_on_top(&mut rt), Some(10), "{size:?}");
        assert_eq!(posts(&mut rt), was, "{size:?}");
        assert_eq!(draft(&mut rt), "half a");
    }
}

/// Flywheel's Direct page with its sheet open, left on its Threads tab, and a thread over both.
fn over_its_own_sheet(size: (f32, f32)) -> Runtime<State> {
    let fake = talked();
    let mut rt = direct_page(&fake, size);
    open_from_name(&mut rt);
    press(&mut rt, "sheet-tab-threads");
    open_thread(&mut rt, 10);
    rt
}

#[test]
fn a_sheet_already_open_under_the_thread_is_shown_on_top_and_is_the_only_one() {
    for size in [WIDE, PHONE] {
        let mut rt = over_its_own_sheet(size);
        assert_eq!(held(&mut rt), 1);
        follow(&mut rt, FLYWHEEL);
        assert_eq!(on_top(&mut rt).as_deref(), Some("flywheel"));
        assert_eq!(held(&mut rt), 1, "{size:?}: no second copy");
        back(&mut rt);
        assert_eq!(thread_on_top(&mut rt), Some(10), "{size:?}");
        back(&mut rt);
        assert_eq!(
            on_top(&mut rt).as_deref(),
            Some("flywheel"),
            "the page's own sheet is there"
        );
        assert_eq!(held(&mut rt), 1);
        back(&mut rt);
        assert_eq!(on_top(&mut rt), None);
        assert_eq!(held(&mut rt), 0);
    }
}

#[test]
fn moving_to_another_place_closes_the_sheet_and_the_place_comes_back_with_its_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = at(&fake, WIDE, "channel-general");
    open_thread(&mut rt, 10);
    let was = scrolled_with_a_draft(&mut rt);
    follow(&mut rt, FLYWHEEL);
    go(&mut rt, "channel-eval");
    assert_eq!((on_top(&mut rt), thread_on_top(&mut rt)), (None, None));
    go(&mut rt, "channel-general");
    until(&mut rt, thread_read(10));
    frames(&mut rt);
    assert_eq!(
        thread_on_top(&mut rt),
        Some(10),
        "its thread, not the sheet"
    );
    assert_eq!((draft(&mut rt), held(&mut rt)), ("half a".into(), 0));
    assert_eq!(posts(&mut rt), was, "scrolled where it was");

    // The place already on screen: the sheet closes and the thread stays.
    follow(&mut rt, FLYWHEEL);
    go(&mut rt, "channel-general");
    assert_eq!((thread_on_top(&mut rt), held(&mut rt)), (Some(10), 0));
}

#[test]
fn a_roles_page_keeps_its_own_sheet_and_not_the_one_opened_from_its_thread() {
    let mut rt = over_its_own_sheet(WIDE);
    // The coordinator's, over the thread in flywheel's page.
    follow(&mut rt, "thread-subscriber-5");
    assert_eq!(on_top(&mut rt).as_deref(), Some("coordinator"));
    go(&mut rt, "channel-general");
    assert_eq!(held(&mut rt), 0);
    go(&mut rt, "role-flywheel");
    until(&mut rt, thread_read(10));
    back(&mut rt);
    assert_eq!(on_top(&mut rt).as_deref(), Some("flywheel"));
}

/// The fixtures with a list of threads for flywheel that holds its own conversation.
fn conversing() -> Arc<Fake> {
    let fake = talked();
    fake.serve("/api/topics?state=any&role=flywheel", standing_list());
    fake
}

#[test]
fn from_900_points_the_conversations_row_moves_to_the_direct_page_and_the_place_keeps_its_thread() {
    let fake = conversing();
    let mut rt = at(&fake, WIDE, "channel-general");
    open_thread(&mut rt, 10);
    follow(&mut rt, FLYWHEEL);
    press(&mut rt, "sheet-tab-threads");
    press(&mut rt, "sheet-thread-90");
    frames(&mut rt);
    assert_eq!(main_place(&mut rt), Some(role("flywheel")));
    assert_eq!((on_top(&mut rt), thread_on_top(&mut rt)), (None, None));
    go(&mut rt, "channel-general");
    until(&mut rt, thread_read(10));
    assert_eq!(held(&mut rt), 0);
}

#[test]
fn from_900_points_the_conversations_row_changes_nothing_beside_its_direct_page() {
    let fake = conversing();
    let mut rt = direct_page(&fake, WIDE);
    open_thread(&mut rt, 10);
    follow(&mut rt, FLYWHEEL);
    press(&mut rt, "sheet-tab-threads");
    let depth = read(&mut rt, |st| st.depth());
    press(&mut rt, "sheet-thread-90");
    frames(&mut rt);
    assert_eq!(read(&mut rt, |st| st.depth()), depth);
    assert_eq!(on_top(&mut rt).as_deref(), Some("flywheel"));

    // Where the thread covers the page, the page is not on screen: the row shows it.
    let mut rt = direct_page(&fake, COVERED);
    open_thread(&mut rt, 10);
    assert!(
        read(&mut rt, crate::ui::rail_covers),
        "the thread covers the page"
    );
    follow(&mut rt, FLYWHEEL);
    press(&mut rt, "sheet-tab-threads");
    press(&mut rt, "sheet-thread-90");
    frames(&mut rt);
    assert_eq!((on_top(&mut rt), thread_on_top(&mut rt)), (None, None));
    assert_eq!(main_place(&mut rt), Some(role("flywheel")));
}

#[test]
fn under_900_points_the_conversations_row_opens_the_page_and_back_returns_to_the_threads_tab() {
    let fake = conversing();
    for size in [PHONE, NARROW] {
        // From a channel no page of flywheel is open; from its Direct page one is on the stack.
        for from in ["channel-general", "role-flywheel"] {
            let mut rt = at(&fake, size, from);
            open_thread(&mut rt, 10);
            follow(&mut rt, FLYWHEEL);
            press(&mut rt, "sheet-tab-threads");
            press(&mut rt, "sheet-thread-90");
            until(&mut rt, |st| {
                matches!(st.top(), Screen::Channel(c) if c.place == role("flywheel")
                    && matches!(c.read, channel::Read::Ready))
            });
            frames(&mut rt);
            assert!(has(&rt, "channel-list"), "{size:?} {from}");
            let pages = read(&mut rt, |st| {
                st.screens
                    .iter()
                    .filter(|(_, s)| matches!(s, Screen::Channel(c) if c.place == role("flywheel")))
                    .count()
            });
            assert_eq!(pages, 1, "{size:?} {from}");
            back(&mut rt);
            assert!(
                read(&mut rt, |st| matches!(
                    st.top(),
                    Screen::Sheet(s) if s.role == "flywheel" && s.tab == Tab::Threads
                )),
                "{size:?} {from}"
            );
            back(&mut rt);
            assert_eq!(thread_on_top(&mut rt), Some(10), "{size:?} {from}");
        }
    }
}

/// The fixtures with a list of threads for flywheel that holds thread 11, a copy of thread 10.
fn with_another_thread() -> Arc<Fake> {
    let fake = talked();
    let mut list: serde_json::Value = serde_json::from_str(&standing_list()).unwrap();
    list["topics"][0]["id"] = json!(11);
    list["topics"][0]["root_text"] = json!("A question");
    fake.serve("/api/topics?state=any&role=flywheel", list.to_string());
    let mut body: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    body["id"] = json!(11);
    fake.serve("/api/topics/11", body.to_string());
    fake
}

/// The tab's other rows open their thread in its home, as from the Direct page.
#[test]
fn another_row_of_the_threads_tab_opens_its_thread_and_leaves_no_sheet_beside_it() {
    let fake = with_another_thread();
    for size in [WIDE, PHONE] {
        let mut rt = at(&fake, size, "channel-general");
        open_thread(&mut rt, 10);
        follow(&mut rt, FLYWHEEL);
        press(&mut rt, "sheet-tab-threads");
        press(&mut rt, "sheet-thread-11");
        until(&mut rt, thread_read(11));
        frames(&mut rt);
        assert_eq!(thread_on_top(&mut rt), Some(11), "{size:?}");
        assert!(has(&rt, "thread-posts"));
    }
}

#[test]
fn a_second_thread_and_its_sheet_leave_the_first_scrolled_where_it_was() {
    let fake = with_another_thread();
    for size in [PHONE, NARROW] {
        for scrolled in [false, true] {
            let mut rt = at(&fake, size, "channel-general");
            open_thread(&mut rt, 10);
            let first = scrolled_with_a_draft(&mut rt);
            follow(&mut rt, FLYWHEEL);
            press(&mut rt, "sheet-tab-threads");
            press(&mut rt, "sheet-thread-11");
            until(&mut rt, thread_read(11));
            frames(&mut rt);
            if scrolled {
                scrolled_with_a_draft(&mut rt);
                // Not as far up as the first, so the two places differ.
                let [x, y, w, h] = rect(&rt, "thread-posts");
                rt.wheel(x + w / 2.0, y + h / 2.0, -100.0);
                frames(&mut rt);
            }
            let second = posts(&mut rt);
            follow(&mut rt, "thread-subscriber-5");
            back(&mut rt);
            frames(&mut rt);
            assert_eq!(thread_on_top(&mut rt), Some(11), "{size:?}");
            // Not asked of a second thread that was scrolled up: it shows its foot here, as it
            // did before the first thread's place was kept apart from it.
            if !scrolled {
                assert_eq!(posts(&mut rt), second, "{size:?}");
            }
            back(&mut rt);
            back(&mut rt);
            frames(&mut rt);
            assert_eq!(thread_on_top(&mut rt), Some(10), "{size:?}");
            assert_eq!(posts(&mut rt), first, "{size:?} {scrolled}");
        }
    }
}
