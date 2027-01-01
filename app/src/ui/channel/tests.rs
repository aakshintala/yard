use rune::{ClipboardContent, Key, KeyEvent, Mods, Runtime};
use serde_json::{Value, json};

use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{
    KEPT, MAC, PHONE, WIDE, compare, has, home_settled, kept, placeholder, press, read, rect,
    runtime, texts, until,
};

fn root_id(page: &Value) -> u64 {
    page["topics"][0]["id"].as_u64().unwrap()
}

#[test]
fn untagged_channel_composer_shows_the_routed_role_and_tags_override_it() {
    for size in [PHONE, (834.0, 1194.0), MAC] {
        for (answer, active, expected) in [
            (Some("flywheel"), Some(true), "New thread goes to Lantern"),
            (Some("flywheel"), Some(false), "New thread goes to surveyor"),
            (Some("removed"), None, "New thread goes to surveyor"),
            (None, None, "New thread goes to surveyor"),
        ] {
            let fake = Arc::new(Fake::console());
            let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
            nav["triage"] = json!("surveyor");
            nav["roles"]["flywheel"]["name"] = json!("Lantern");
            nav["roles"]["flywheel"]["takes_activations"] = json!(active);
            let work = nav["works"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|work| work["slug"] == "identities")
                .unwrap();
            work["answers"] = json!(answer);
            fake.serve("/api/nav", nav.to_string());
            let mut rt = opened(&fake, size, "channel-identities");
            assert!(
                texts(&rt).iter().any(|text| text == expected),
                "{size:?}: {:?}",
                texts(&rt)
            );
            crate::ui_tests::tap(&mut rt, "compose-text");
            typed(&mut rt, "@surveyor ");
            rt.frame(1.0 / 60.0);
            assert!(
                !has(&rt, "channel-recipient"),
                "tagged threads do not use the channel default"
            );
        }
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["triage"] = json!("surveyor");
        fake.serve("/api/nav", nav.to_string());
        let rt = opened(&fake, size, "channel-general");
        assert!(
            texts(&rt)
                .iter()
                .any(|text| text == "New thread goes to surveyor")
        );
    }
}

#[test]
fn redirected_draft_follows_destination_and_its_refreshed_answering_role() {
    for size in [PHONE, (834.0, 1194.0), MAC] {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["triage"] = json!("surveyor");
        for role in ["flywheel", "switchyard"] {
            nav["roles"][role]["takes_activations"] = json!(true);
        }
        for work in nav["works"].as_array_mut().unwrap() {
            if work["slug"] == "identities" {
                work["answers"] = json!("flywheel");
            }
            if work["slug"] == "eval" {
                work["answers"] = json!("switchyard");
            }
        }
        fake.serve("/api/nav", nav.to_string());
        let mut rt = opened(&fake, size, "channel-identities");
        assert!(texts(&rt).contains(&"New thread goes to flywheel".into()));
        crate::ui_tests::tap(&mut rt, "compose-text");
        typed(&mut rt, "#gen");
        crate::ui_tests::tap(&mut rt, "choice-general");
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"New thread goes to surveyor".into()));
        typed(&mut rt, " #eval");
        crate::ui_tests::tap(&mut rt, "choice-eval");
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"New thread goes to switchyard".into()));
        rt.update(|st, _| {
            for (_, screen) in &mut st.screens {
                if let Screen::Home(home) = screen
                    && let home::Read::Ready(lists) = &mut home.read
                {
                    lists
                        .nav
                        .works
                        .iter_mut()
                        .find(|w| w.slug == "eval")
                        .unwrap()
                        .answers = Some("flywheel".into());
                }
            }
            nav_landed(st);
        });
        rt.frame(1.0 / 60.0);
        assert!(texts(&rt).contains(&"New thread goes to flywheel".into()));
    }
}

#[test]
fn channel_entry_shows_names_from_its_root_on_both_devices() {
    let fake = Arc::new(Fake::console());
    let mut page: Value = serde_json::from_str(&crate::fixtures::topics::page(
        crate::fixtures::topics::THREADS,
        "work=identities&order=started",
    ))
    .unwrap();
    let mut root = page["topics"].as_array().unwrap()[0].clone();
    root["for"] = json!(["owner", "unknown-role"]);
    root["fyi"] = json!(["flywheel"]);
    page["topics"] = json!([root]);
    page["next_before"] = Value::Null;
    fake.serve(
        "/api/topics?work=identities&state=any&order=started",
        page.to_string(),
    );
    for (size, device) in [(PHONE, "phone"), (WIDE, "mac")] {
        for (dark, theme) in [(false, "light"), (true, "dark")] {
            let mut rt = opened(&fake, size, "channel-identities");
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            let words = texts(&rt);
            let id = root_id(&page);
            let label = crate::ui_tests::element(&rt, &format!("acts-entry-{id}"))
                .and_then(|e| e.accessible_name)
                .unwrap();
            assert!(
                label.contains("to you, unknown-role") && label.contains("fyi flywheel"),
                "{label}"
            );
            assert!(
                words
                    .iter()
                    .any(|w| w.contains("to you, unknown-role") && w.contains("fyi")),
                "{words:?}"
            );
            compare(&mut rt, &format!("recipients-channel-{device}-{theme}"));
        }
    }
}

#[test]
fn returning_to_a_visited_channel_shows_kept_rows_immediately() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    rt.update(|st, _| {
        let c = find(st).expect("open channel");
        assert!(!c.rows.is_empty(), "fixture has channel rows");
        let place = c.place.clone();
        crate::ui::back(st);
        open_as(st, place, false);
        let c = find(st).expect("reopened channel");
        assert!(
            matches!(c.read, Read::Ready) && !c.rows.is_empty(),
            "return should show kept rows without loading"
        );
    });
}

#[test]
fn failed_unread_seek_waits_before_retrying() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    rt.update(|st, tx| {
        let c = find(st).expect("open channel");
        c.seek = Some(1);
        c.next_before = Some(6);
        c.older = true;
        let (place, round) = (c.place.clone(), c.round);
        landed(
            st,
            &place,
            Some(6),
            round,
            Err(ReadError::NoAnswer),
            Proof::default(),
        );
        assert_eq!(find(st).unwrap().seek, Some(1));
        assert!(!find(st).unwrap().older);
        unread::seek(st, tx);
        assert!(
            !find(st).unwrap().older,
            "the next seek frame immediately retried the failed older-page read"
        );
    });
}

/// Starts a failed older read at a known scroll position.
fn fail_seek(st: &mut State) {
    let c = find(st).unwrap();
    c.seek = Some(1);
    c.next_before = Some(6);
    c.older = true;
    c.reach.set(Some([30.0, 100.0]));
    let (place, round) = (c.place.clone(), c.round);
    landed(
        st,
        &place,
        Some(6),
        round,
        Err(ReadError::NoAnswer),
        Proof::default(),
    );
}

#[test]
fn seek_retries_on_the_frame_clock_with_bounded_requests() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    fake.fail_reads(
        "/api/topics?work=identities&state=any&order=started&before=6",
        Some(500),
    );
    rt.update(|st, _| {
        let reach = find(st).unwrap().reach.get();
        fail_seek(st);
        find(st).unwrap().seek_reach = reach;
        st.due = Some(f64::INFINITY);
    });
    for (n, wait) in [1.0, 2.0, 10.0, 10.0].into_iter().enumerate() {
        let (due, now) = read(&mut rt, |st| {
            let c = st
                .screens
                .iter()
                .find_map(|(_, s)| match s {
                    Screen::Channel(c) => Some(c),
                    _ => None,
                })
                .unwrap();
            (c.seek_due.unwrap(), st.clock)
        });
        assert!(due - now <= wait + 0.00001 && due - now > wait - 0.2);
        let step = (due - now - 0.01) / 60.0;
        for _ in 0..60 {
            rt.frame(step);
            assert!(!channel(&mut rt, |c| c.older), "retry before deadline");
        }
        rt.frame(0.02);
        assert!(channel(&mut rt, |c| c.older), "retry {n} at deadline");
        // Let the real fake response land before issuing another read.
        until(&mut rt, |st| {
            st.screens.iter().any(|(_, s)| matches!(s, Screen::Channel(c) if !c.older && c.seek_fails == (n + 2) as u32))
        });
    }
}

#[test]
fn failed_seek_deadlines_are_one_three_thirteen_and_twenty_three_seconds() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    rt.update(|st, tx| {
        let start = st.clock;
        fail_seek(st);
        for (elapsed, next) in [(1.0, 3.0), (3.0, 13.0), (13.0, 23.0)] {
            assert_eq!(find(st).unwrap().seek_due, Some(start + elapsed));
            st.clock = start + elapsed - 0.001;
            unread::seek(st, tx);
            assert!(!find(st).unwrap().older);
            st.clock = start + elapsed;
            let c = find(st).unwrap();
            let (place, round) = (c.place.clone(), c.round);
            landed(
                st,
                &place,
                Some(6),
                round,
                Err(ReadError::NoAnswer),
                Proof::default(),
            );
            assert_eq!(find(st).unwrap().seek_due, Some(start + next));
        }
    });
}

#[test]
fn scrolling_cancels_seek_and_manual_top_reads_without_waiting() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    rt.update(|st, tx| {
        fail_seek(st);
        unread::seek(st, tx); // relaid has temporarily removed the measurement
        assert_eq!(find(st).unwrap().seek, Some(1));
        find(st).unwrap().reach.set(Some([50.0, 100.0]));
        unread::seek(st, tx);
        let c = find(st).unwrap();
        assert_eq!(
            (c.seek, c.seek_due, c.seek_fails, c.seek_reach),
            (None, None, 0, None)
        );
        c.reach.set(Some([0.0, 100.0]));
        top_shown(st);
        assert!(
            find(st).unwrap().older,
            "manual top read starts immediately"
        );
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if !c.older))
    });
}

#[test]
fn mark_all_clears_every_seek_retry_field() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    rt.update(|st, _| {
        fail_seek(st);
        find(st).unwrap().seek_fails = 3;
        unread::read_all(st);
        let c = find(st).unwrap();
        assert_eq!(
            (c.seek, c.seek_due, c.seek_fails, c.seek_reach),
            (None, None, 0, None)
        );
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.all.is_none()))
    });
    rt.update(|st, _| {
        fail_seek(st);
        let now = st.clock;
        assert_eq!(find(st).unwrap().seek_due, Some(now + 1.0));
    });
}

#[test]
fn hidden_channel_waits_and_rail_channel_keeps_polling() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, "channel-identities");
        rt.update(|st, _| {
            if size == PHONE {
                fail_seek(st);
            }
            crate::ui::thread::open(st, KEPT.into(), 1, "Thread".into());
        });
        rt.frame(0.1);
        let reads = |fake: &Fake| {
            fake.asked()
                .iter()
                .filter(|u| u.ends_with("/api/topics?work=identities&state=any&order=started"))
                .count()
        };
        let before = channel(&mut rt, |c| c.round);
        let asked = reads(&fake);
        if size == PHONE {
            assert_eq!(
                channel(&mut rt, |c| (
                    c.seek,
                    c.seek_due,
                    c.seek_fails,
                    c.seek_reach
                )),
                (None, None, 0, None)
            );
        }
        for _ in 0..3 {
            rt.frame(10.1);
            if size == MAC {
                until(&mut rt, |st| {
                    st.screens
                        .iter()
                        .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
                });
            }
        }
        if size == PHONE {
            assert_eq!(channel(&mut rt, |c| c.round), before);
            assert_eq!(reads(&fake), asked);
            rt.update(|st, _| crate::ui::back(st));
            rt.frame(0.1);
            assert_eq!(channel(&mut rt, |c| c.round), before + 1);
            until(&mut rt, |st| {
                st.screens
                    .iter()
                    .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
            });
            assert_eq!(reads(&fake), asked + 1);
        } else {
            assert_eq!(channel(&mut rt, |c| c.round), before + 3);
            assert_eq!(reads(&fake), asked + 3);
        }
    }
}

#[test]
fn pulling_a_channel_starts_a_read_and_waits_for_it() {
    let fake = Arc::new(Fake::console());
    let mut page: Value = serde_json::from_str(&crate::fixtures::topics::page(
        crate::fixtures::topics::THREADS,
        "work=identities&order=started",
    ))
    .unwrap();
    page["topics"] = json!([]);
    page["next_before"] = Value::Null;
    let path = "/api/topics?work=identities&state=any&order=started";
    fake.serve(path, page.to_string());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    fake.hold_reads(path);
    let before = fake.asked().len();
    crate::ui_tests::pull_down(&mut rt);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
        if fake.blocked() > 0 {
            break;
        }
    }
    assert!(
        fake.blocked() > 0,
        "the gesture held its read within a few frames"
    );
    assert!(
        fake.asked().len() > before,
        "the gesture starts a channel read before its timer"
    );
    assert!(has(&rt, "channel-pull-spinner"));
    rt.update(|_, tx| tx.scroll_to_instant("channel-list", 0.0, 0.0));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let asked = fake.asked().len();
    crate::ui_tests::pull_down(&mut rt);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        fake.asked().len(),
        asked,
        "a second pull while busy starts no read"
    );
    assert!(
        has(&rt, "channel-pull-spinner"),
        "the first read remains visibly busy"
    );
    fake.release_reads();
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.pull_busy),
    );
    assert!(!has(&rt, "channel-pull-spinner"));

    fake.fail_reads(path, Some(500));
    crate::ui_tests::pull_down(&mut rt);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.pull_busy),
    );
    assert!(!has(&rt, "channel-pull-spinner"));

    let rows_before = texts(&rt);
    rt.update(|_, tx| tx.scroll_to_instant("channel-list", 0.0, 0.0));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let asked_before_failure = fake.asked().len();
    fake.fail_reads(path, Some(500));
    crate::ui_tests::pull_down(&mut rt);
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.pull_busy),
    );
    assert!(
        fake.asked().len() > asked_before_failure,
        "the failed pull issued a read"
    );
    assert!(!has(&rt, "channel-pull-spinner"));
    assert_eq!(
        texts(&rt),
        rows_before,
        "a failed refresh keeps the channel content"
    );
}

fn home(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt
}

fn ready(st: &State) -> bool {
    matches!(st.top(), Screen::Channel(c) if !matches!(c.read, Read::Loading))
        || st
            .screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if !matches!(c.read, Read::Loading)))
}

/// Home, then the row keyed `row`, with its threads read.
pub(crate) fn opened(fake: &Arc<Fake>, size: (f32, f32), row: &str) -> Runtime<State> {
    let mut rt = home(fake, size);
    crate::ui_tests::tap(&mut rt, row);
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    rt
}

pub(super) fn channel<T: 'static>(
    rt: &mut Runtime<State>,
    f: impl FnOnce(&Channel) -> T + 'static,
) -> T {
    read(rt, |st| {
        let c = st
            .screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Channel(c) => Some(c),
                _ => None,
            })
            .expect("a channel is open");
        f(c)
    })
}

fn typed(rt: &mut Runtime<State>, s: &str) {
    for c in s.chars() {
        press(rt, Key::Text(c.to_string()));
    }
}

fn sent(fake: &Fake) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(m, url, _)| *m == Method::Json && url == &format!("{KEPT}/api/topics"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

#[test]
fn a_channel_draws_one_entry_per_thread_in_started_order() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    assert!(
        fake.asked().contains(&format!(
            "{KEPT}/api/topics?work=identities&state=any&order=started"
        )),
        "{:?}",
        fake.asked()
    );
    let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
    // Root id is the order they started in; 80's `at` is earlier, and is not sorted on.
    assert_eq!(ids, [10, 75, 80, 85]);
    for id in ids {
        assert!(has(&rt, &format!("entry-{id}")), "{id}");
    }
    // The owner owes in 10: the tag. 10 holds new replies: the bold line with its dot.
    assert!(has(&rt, "needs-you-10") && has(&rt, "new-10"));
    assert!(texts(&rt).contains(&"8 replies".to_owned()));
    assert!(
        texts(&rt).contains(&"29 Nov".to_owned()),
        "a line for the day"
    );
    // No reply, no line.
    assert!(!has(&rt, "replies-85"));
    // The long root of 85 is cut with its "Show more", and the list, taller than its window
    // and stuck to the foot, cuts its first row at the top.
    assert!(channel(&mut rt, |c| c
        .rows
        .iter()
        .any(|r| r.id == 85 && r.root_more)));
    assert!(has(&rt, "more-85"));
    assert!(
        rect(&rt, "entry-10")[1] < rect(&rt, "channel-list")[1],
        "the first row is cut by the list's top edge"
    );
    crate::access_tests::check(&mut rt, "channel-phone");
    let mut rt = opened(&fake, (PHONE.0, 1600.0), "channel-identities");
    rt.update(|st, _| st.device.phone = true);
    assert!(
        rect(&rt, "entry-10")[1] >= rect(&rt, "channel-list")[1],
        "no row is cut at the top"
    );
    compare(&mut rt, "channel-phone");

    // Tall enough that no row is cut by the list's edge: the ink under a cut differs on the
    // Mac and on Linux, and this drawing is compared on both.
    let mut rt = opened(&fake, (WIDE.0, 1100.0), "channel-identities");
    assert!(has(&rt, "home") && has(&rt, "channel"));
    assert!(
        rect(&rt, "entry-10")[1] >= rect(&rt, "channel-list")[1],
        "no row is cut at the top"
    );
    compare(&mut rt, "channel-1200");
}

#[test]
fn a_channel_lists_threads_by_root_id_and_a_closed_one_keeps_its_place_with_no_done() {
    let fake = Arc::new(Fake::console());
    // Identities holds closed thread 80, which started between 75 and 85.
    let rt = &mut opened(&fake, PHONE, "channel-identities");
    let ids = channel(rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(ids, [10, 75, 80, 85]);
    let tops: Vec<f32> = ids
        .iter()
        .map(|id| rect(rt, &format!("entry-{id}"))[1])
        .collect();
    assert!(
        tops.windows(2).all(|w| w[0] < w[1]),
        "drawn out of order: {tops:?}"
    );
    assert!(!has(rt, "done-80"), "Done is drawn");
    // General holds closed Direct-looking threads too: none is tagged.
    let rt = &mut opened(&fake, PHONE, "channel-general");
    assert!(
        !has(rt, "done-102") && !has(rt, "done-104"),
        "Done is drawn"
    );
}

#[test]
fn a_closed_thread_is_drawn_as_any_other_with_its_tag_and_dot() {
    let fake = Arc::new(Fake::console());
    // Thread 80 is closed in the fixture; owed and unread, it is tagged and dotted.
    let mut body: Value = serde_json::from_str(&crate::fixtures::topics::page(
        crate::fixtures::topics::THREADS,
        "work=identities",
    ))
    .unwrap();
    for t in body["topics"].as_array_mut().unwrap() {
        if t["id"] == 80 {
            t["owes"] = json!(["owner"]);
            t["unread"] = json!(true);
        }
    }
    fake.serve(
        "/api/topics?work=identities&state=any&order=started",
        body.to_string(),
    );
    let rt = opened(&fake, PHONE, "channel-identities");
    assert!(!has(&rt, "done-80"));
    assert!(has(&rt, "needs-you-80") && has(&rt, "new-80"));
}

#[test]
fn in_a_narrow_window_the_title_stays_put_when_the_counts_line_arrives() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, (800.0, 720.0));
    fake.hold_reads("/api/topics?work=identities&state=any&order=started");
    rt.click("channel-identities");
    rt.frame(1.0 / 60.0);
    let title = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting && e.text.as_deref() == Some("Identities"))
            .map(|e| e.rect)
            .next_back()
            .expect("the title")
    };
    let before = title(&rt);
    // The counts line's height is held with nothing drawn in it (D-1056-1).
    let blank = blank_line(&rt);
    assert!(!has(&rt, "channel-counts"));
    fake.release_reads();
    until(&mut rt, ready);
    assert!(has(&rt, "channel-counts"));
    assert_eq!(
        title(&rt),
        before,
        "the title moved when the counts line arrived"
    );
    assert_eq!(
        rect(&rt, "channel-counts")[3],
        blank[3],
        "the held line is not the counts' height"
    );
}

#[test]
fn in_a_narrow_window_a_failed_read_keeps_the_counts_line_blank_and_shows_the_error() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, (800.0, 720.0));
    fake.serve(
        "/api/topics?work=identities&state=any&order=started",
        "not json",
    );
    rt.click("channel-identities");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    assert!(channel(&mut rt, |c| matches!(c.read, Read::Failed)));
    assert!(!has(&rt, "channel-counts"));
    blank_line(&rt);
    let words = texts(&rt);
    assert!(
        words.contains(&"Could not read the threads".to_owned()),
        "{words:?}"
    );
    for placeholder in ["-", "--", "—", "0", "0 threads"] {
        assert!(!words.contains(&placeholder.to_owned()), "{placeholder}");
    }
}

/// The blank line the header holds for the counts: one space, nothing else drawn in it.
fn blank_line(rt: &Runtime<State>) -> [f32; 4] {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting && e.text.as_deref() == Some(" "))
        .map(|e| e.rect)
        .next_back()
        .expect("a blank line held for the counts")
}

#[test]
fn the_header_counts_the_threads_and_those_that_need_you() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, "channel-general");
    assert!(has(&rt, "channel-counts"));
    assert!(
        texts(&rt).contains(&"2 threads, 1 needs you".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn a_role_page_draws_its_direct_threads_and_its_box_names_the_role() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "role-coordinator");
    assert!(
        fake.asked()
            .contains(&format!("{KEPT}/api/direct/coordinator"))
    );
    // Its standing topic, 90, is the conversation: the reply after the root is a message.
    assert!(has(&rt, "message-91"));
    assert!(texts(&rt).contains(&"Coordinator".to_owned()));
    assert_eq!(
        channel(&mut rt, |c| c.draft.empty_text()),
        "Message Coordinator"
    );
    // A message's row draws its swipe's hidden Reply a frame after the messages land, so
    // the drawing waits for them and one more frame, as direct_tests' `opened` does.
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if !c.messages.is_empty()))
    });
    rt.frame(1.0 / 60.0);
    compare(&mut rt, "role-phone");
}

#[test]
fn the_standing_topic_is_not_drawn_as_a_thread_with_a_reply_fold() {
    // The fixture's `standing` is 90, and topic 90 has one reply: the conversation itself.
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, "role-coordinator");
    assert!(
        !has(&rt, "replies-90"),
        "the standing topic is drawn with an N-replies fold"
    );
    assert!(
        !has(&rt, "entry-90"),
        "the standing topic is drawn as a thread entry"
    );
}

#[test]
fn the_box_has_no_role_control_and_no_chip() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, "channel-identities");
    // On iPhone, Send shows once the box holds text (app.md, The box on iPhone).
    assert!(has(&rt, "compose-text") && !has(&rt, "compose-send"));
    assert!(!has(&rt, "compose-panel"));
    let words = texts(&rt);
    for gone in ["Roles", "Let triage choose", "Piece of work"] {
        assert!(!words.contains(&gone.to_owned()), "{gone}");
    }
    assert!(!words.contains(&"#identities ".to_owned()), "{words:?}");
}

#[test]
fn only_the_reply_bubble_opens_its_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    crate::ui_tests::tap(&mut rt, "entry-80");
    rt.frame(1.0 / 60.0);
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))));
    crate::ui_tests::tap(&mut rt, "replies-80");
    rt.frame(1.0 / 60.0);
    let thread = read(&mut rt, |st| match st.top() {
        Screen::Thread(t) => Some(t.id),
        _ => None,
    });
    assert_eq!(thread, Some(80));
    assert_eq!(read(&mut rt, State::depth), 3);
}

#[test]
fn the_mac_new_thread_box_grows_to_forty_percent_of_the_window_then_scrolls() {
    let height = |size: (f32, f32), n: usize| {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, "channel-identities");
        rt.update(move |st, _| {
            if let Some(e) = draft(st) {
                *e = TextEdit::new("line\n".repeat(n));
            }
        });
        for _ in 0..90 {
            rt.frame(1.0 / 60.0);
        }
        rect(&rt, "compose-text")[3]
    };
    let (eight, twenty, sixty) = (height(MAC, 8), height(MAC, 20), height(MAC, 60));
    assert!(twenty > eight + 20.0, "{eight} then {twenty}");
    assert!(
        sixty <= MAC.1 * 0.4 + 0.5 && sixty > MAC.1 * 0.4 - 20.0,
        "{sixty}"
    );
    let taller = height((MAC.0, 1400.0), 60);
    assert!(
        taller <= 1400.0 * 0.4 + 0.5 && taller > sixty + 100.0,
        "{taller}"
    );
}

/// A paste, by Command-Shift-V or by the field's own, is text even of one character: with
/// the list open it closes it, and a pasted `@` opens none, so no name typed after it is a pick.
#[test]
fn a_paste_into_the_new_thread_box_is_never_part_of_a_name_typed_from_an_at() {
    for by_chord in [false, true] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, MAC, "channel-identities");
        let clip = rune::clipboard::memory();
        rt.use_clipboard(&clip);
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        let paste = |rt: &mut Runtime<State>, text: &str| {
            match by_chord {
                true => {
                    clip.set_content(ClipboardContent::new(text));
                    let mods = Mods {
                        cmd: true,
                        shift: true,
                        ..Mods::default()
                    };
                    rt.key(KeyEvent {
                        key: Key::Text("v".into()),
                        mods,
                    });
                }
                false => rt.paste_content(ClipboardContent::new(text)),
            }
            for _ in 0..4 {
                rt.frame(1.0 / 60.0);
            }
        };
        let names = |rt: &mut Runtime<State>| {
            channel(rt, |c| (c.draft.named().len(), c.draft.panel.is_some()))
        };
        // `@`, a pasted `s`, then `urveyor ` typed.
        typed(&mut rt, "@");
        assert_eq!(names(&mut rt), (0, true));
        paste(&mut rt, "s");
        assert_eq!(names(&mut rt), (0, false), "the paste closes the list");
        typed(&mut rt, "urveyor ");
        assert_eq!(
            channel(&mut rt, |c| c.draft.text().to_owned()),
            "@surveyor "
        );
        assert_eq!(names(&mut rt), (0, false), "chord {by_chord}");
        // A pasted `@` opens no list: the name typed after it is text.
        rt.update(|st, _| {
            let e = draft(st).unwrap();
            let n = e.text.len();
            e.set_selection(0, n);
        });
        press(&mut rt, Key::Backspace);
        paste(&mut rt, "@");
        assert_eq!(names(&mut rt), (0, false), "a pasted @ opens no list");
        typed(&mut rt, "surveyor ");
        assert_eq!(names(&mut rt), (0, false), "chord {by_chord}");
    }
}

/// Return makes a new line in the iPhone new-thread box and starts no thread (t-1141).
#[test]
fn return_inserts_newline_in_the_phone_new_thread_box_and_sends_nothing() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "Hi");
    press(&mut rt, Key::Enter);
    rt.frame(1.0 / 60.0);
    let text = channel(&mut rt, |c| c.draft.text().to_owned());
    assert_eq!(text, "Hi\n", "Return made a new line");
    assert!(sent(&fake).is_empty(), "nothing was sent");
}

#[test]
fn tab_picks_the_marked_role_in_the_mac_box_and_leaves_focus_where_it_is() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, MAC, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "@sur");
    assert!(has(&rt, "compose-panel") && has(&rt, "choice-surveyor"));
    press(&mut rt, Key::Tab);
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "compose-panel"));
    let text = channel(&mut rt, |c| c.draft.text().to_owned());
    assert_eq!(text, "@surveyor ");
    // Tab with the panel shut goes on to Send, as it does in plain text.
    typed(&mut rt, "look");
    press(&mut rt, Key::Tab);
    let on_send = crate::ui_tests::on_screen(&rt)
        .iter()
        .any(|e| e.focused && e.key.as_deref() == Some("compose-send"));
    assert!(on_send, "the next Tab moves to Send");
}

#[test]
fn picking_from_a_restored_panel_uses_the_current_display_name() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav["roles"]["surveyor"]["name"] = json!("Night Owl");
        fake.serve("/api/nav", nav.to_string());
        let mut rt = opened(&fake, size, "channel-identities");
        crate::ui_tests::tap(&mut rt, "compose-text");
        typed(&mut rt, "hello @sur");
        rt.update(|st, _| {
            let c = find(st).unwrap();
            c.draft = Draft::restored(c.draft.saved()).placed(c.place.start());
            pick(st, Named::Tag("surveyor".into()));
        });
        assert_eq!(
            channel(&mut rt, |c| c.draft.text().to_owned()),
            "hello @Night Owl "
        );
        let sent = channel(&mut rt, |c| c.draft.sending(&c.names));
        assert_eq!(sent.text, "hello @surveyor");
        assert_eq!(sent.tags, ["surveyor"]);
        assert_eq!(sent.work.as_deref(), Some("identities"));
    }
}

#[test]
fn the_box_starts_a_thread_in_the_channel_naming_roles_by_at() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "@sur");
    assert!(has(&rt, "compose-panel") && has(&rt, "choice-surveyor"));
    assert!(!has(&rt, "choice-flywheel"), "letters narrow the panel");
    compare(&mut rt, "channel-panel-phone");
    crate::ui_tests::tap(&mut rt, "choice-surveyor");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "compose-panel"));
    typed(&mut rt, "can you look");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.sending && c.draft.text().is_empty()),
    );
    assert_eq!(
        sent(&fake),
        [json!({
            "text": "@surveyor can you look",
            "work": "identities",
            "to": null,
            "tags": ["surveyor"],
            "files": [],
        })]
    );
}

#[test]
fn the_box_on_a_role_page_starts_a_direct_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "role-surveyor");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "hello");
    // On iPhone Return makes a new line; Send sends (t-1141).
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.sending),
    );
    assert_eq!(
        sent(&fake),
        [json!({
            "text": "hello",
            "work": null,
            "to": "surveyor",
            "tags": [],
            "files": [],
        })]
    );
}

#[test]
fn hash_in_the_box_opens_the_channels_and_escape_closes_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-general");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "#");
    assert!(has(&rt, "compose-panel") && has(&rt, "choice-general"));
    press(&mut rt, Key::Escape);
    assert!(!has(&rt, "compose-panel"));
}

#[test]
fn a_refused_send_keeps_the_text_and_says_why() {
    let fake = Arc::new(Fake::console());
    fake.answer_writes(401, r#"{"ok":false,"error":"sign_in"}"#);
    let mut rt = opened(&fake, PHONE, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "hi");
    crate::ui_tests::tap(&mut rt, "compose-send");
    // The sign-in sheet opens; Cancel gives the line (app.md, Sign-in).
    until(&mut rt, |st| st.signin.open);
    crate::ui_tests::tap(&mut rt, "signin-cancel");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.line.is_some()),
    );
    assert!(texts(&rt).contains(&"Not sent: sign in to Yard first".to_owned()));
    // yardd answered: the refusal is certain, so there is nothing to check and Send stays.
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert!(!channel(&mut rt, |c| c.checking()));
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi");
}

/// `n` open threads in eval, ids 1 to `n`, a day apart, each unread.
pub(super) fn many(n: i64) -> String {
    let first: Value =
        serde_json::from_str::<Value>(crate::fixtures::topics::THREADS).unwrap()["topics"][0]
            .clone();
    let topics: Vec<Value> = (1..=n)
        .map(|i| {
            let mut t = first.clone();
            t["id"] = i.into();
            t["title"] = format!("Thread {i}").into();
            t["at"] = (1_796_000_000_000 + i * 3_600_000).into();
            t["replies"] = 1.into();
            t["owes"] = json!([]);
            t["unread"] = true.into();
            t
        })
        .collect();
    json!({ "topics": topics }).to_string()
}

#[test]
fn older_threads_are_read_on_reaching_the_top() {
    let fake = Arc::new(Fake::console());
    let threads = many(35);
    // Both pages of this channel, in place of the console's fixture.
    fake.serve(
        "/api/topics?work=eval&state=any&order=started",
        crate::fixtures::topics::page(&threads, "work=eval"),
    );
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=6",
        crate::fixtures::topics::page(&threads, "work=eval&before=6"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 30);
    assert!(!fake.asked().iter().any(|u| u.ends_with("before=6")));
    // The owner scrolls up through the list: reaching the top asks for the older page.
    let start = std::time::Instant::now();
    while channel(&mut rt, |c| c.rows.len()) < 35 {
        rt.wheel(195.0, 400.0, 600.0);
        for _ in 0..4 {
            rt.frame(1.0 / 60.0);
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(start.elapsed().as_secs() < 20, "the top was never reached");
    }
    assert!(fake.asked().iter().any(|u| u.ends_with("before=6")));
    let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(ids, (1..=35).collect::<Vec<u64>>());
}

/// 35 threads as `many` makes them, whose five oldest roots have the newest `at`: a clock
/// that stepped back after they were made. Thread 1 needs the owner.
fn stepped_back() -> String {
    let mut body: Value = serde_json::from_str(&many(35)).unwrap();
    for t in body["topics"].as_array_mut().unwrap() {
        let id = t["id"].as_i64().unwrap();
        if id <= 5 {
            t["at"] = (1_797_000_000_000 + id * 3_600_000).into();
        }
        if id == 1 {
            t["owes"] = json!(["owner"]);
        }
    }
    body.to_string()
}

fn serve_two_pages(fake: &Fake, threads: &str) {
    fake.serve(EVAL, crate::fixtures::topics::page(threads, "work=eval"));
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=6",
        crate::fixtures::topics::page(threads, "work=eval&before=6"),
    );
}

#[test]
fn an_older_page_goes_above_the_newest_by_root_id_whatever_its_at() {
    let fake = Arc::new(Fake::console());
    serve_two_pages(&fake, &stepped_back());
    let mut rt = opened(&fake, PHONE, "channel-eval");
    rt.update(|st, _| top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(
        ids,
        (1..=35).collect::<Vec<u64>>(),
        "by `at` the five oldest would be last"
    );
    // A read again of the newest page keeps them where they are.
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
    });
    let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(ids, (1..=35).collect::<Vec<u64>>());
}

#[test]
fn the_header_counts_the_whole_channel_before_its_older_page_is_read() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["works"][0]["open"] = 35.into();
    nav["works"][0]["needs_you"] = 1.into();
    fake.serve("/api/nav", nav.to_string());
    serve_two_pages(&fake, &stepped_back());
    let mut rt = opened(&fake, PHONE, "channel-eval");
    // Thread 1, the one that needs the owner, is on the page not yet read.
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 30);
    assert!(
        texts(&rt).contains(&"35 threads, 1 needs you".to_owned()),
        "{:?}",
        texts(&rt)
    );
    rt.update(|st, _| top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).contains(&"35 threads, 1 needs you".to_owned()),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn the_button_steps_through_unseen_threads_in_the_order_they_are_drawn() {
    let fake = Arc::new(Fake::console());
    let mut body: Value = serde_json::from_str(&many(12)).unwrap();
    // The clock stepped back after thread 3: its `at` is the earliest, and it is not moved.
    body["topics"][2]["at"] = 1.into();
    fake.serve(
        EVAL,
        crate::fixtures::topics::page(&body.to_string(), "work=eval"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    let drawn = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(drawn, (1..=12).collect::<Vec<u64>>());
    let unseen = channel(&mut rt, Channel::unseen);
    assert!(
        unseen.len() >= 2 && unseen.windows(2).all(|w| w[0] < w[1]),
        "{unseen:?}"
    );
    crate::ui_tests::tap(&mut rt, "new-replies");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(channel(&mut rt, |c| c.stepped), Some(unseen[0]));
}

/// The thread `text` as the owner's list would read it, started at `at`.
fn started(id: i64, text: &str, at: i64) -> Value {
    let mut t: Value =
        serde_json::from_str::<Value>(crate::fixtures::topics::THREADS).unwrap()["topics"][0]
            .clone();
    t["id"] = id.into();
    t["title"] = text.into();
    t["root_text"] = text.into();
    t["root_more"] = false.into();
    t["from"] = "owner".into();
    t["at"] = at.into();
    t["last_at"] = at.into();
    t["replies"] = 0.into();
    t["owes"] = json!([]);
    t["unread"] = false.into();
    t
}

pub(super) const EVAL: &str = "/api/topics?work=eval&state=any&order=started";

fn serve_eval(fake: &Fake, rows: Vec<Value>) {
    let body = json!({ "topics": rows }).to_string();
    fake.serve(EVAL, crate::fixtures::topics::page(&body, "work=eval"));
}

/// Types `text` in the box of an open page and presses Send.
fn compose_and_send(rt: &mut Runtime<State>, text: &str) {
    crate::ui_tests::tap(rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(rt, Key::End);
    typed(rt, text);
    crate::ui_tests::tap(rt, "compose-send");
}

fn eval_page(fake: &Arc<Fake>) -> Runtime<State> {
    serve_eval(fake, vec![]);
    opened(fake, PHONE, "channel-eval")
}

#[test]
fn the_page_reads_again_every_ten_seconds_and_shows_a_reply_that_came() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    assert!(texts(&rt).contains(&"8 replies".to_owned()));
    // A reply to thread 10 arrives while the page is open.
    let mut body: Value = serde_json::from_str(&crate::fixtures::topics::page(
        crate::fixtures::topics::THREADS,
        "work=identities",
    ))
    .unwrap();
    for t in body["topics"].as_array_mut().unwrap() {
        if t["id"] == 10 {
            t["replies"] = 9.into();
        }
    }
    fake.serve(
        "/api/topics?work=identities&state=any&order=started",
        body.to_string(),
    );
    let reads = |f: &Fake| {
        f.asked()
            .iter()
            .filter(|u| u.contains("work=identities"))
            .count()
    };
    let before = reads(&fake);
    rt.frame(5.0);
    assert_eq!(reads(&fake), before, "not before ten seconds");
    rt.frame(5.5);
    until(&mut rt, |_| reads(&fake) > before);
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if c.rows.iter().any(|r| r.id == 10 && r.replies == 9))
        })
    });
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"9 replies".to_owned()));
}

#[test]
fn a_read_that_found_nothing_new_changes_nothing_and_keeps_older_threads() {
    let fake = Arc::new(Fake::console());
    let threads = many(35);
    fake.serve(EVAL, crate::fixtures::topics::page(&threads, "work=eval"));
    fake.serve(
        "/api/topics?work=eval&state=any&order=started&before=6",
        crate::fixtures::topics::page(&threads, "work=eval&before=6"),
    );
    let mut rt = opened(&fake, PHONE, "channel-eval");
    rt.update(|st, _| top_shown(st));
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.len() == 35))
    });
    let laid = channel(&mut rt, |c| c.laid);
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Channel(c) if c.fresh.is_none()))
    });
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 35, "older threads stay");
    assert!(channel(&mut rt, |c| c.laid) >= laid, "not placed again");
    assert_eq!(channel(&mut rt, |c| c.next_before), None);
}

#[test]
fn an_answer_to_a_read_before_the_send_does_not_hide_the_thread_it_started() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    let place = channel(&mut rt, |c| c.place.clone());
    // A read of the newest page starts; a thread is sent, and the page is read again; then
    // the first read lands, with the page as it was before the send.
    let old = channel(&mut rt, |c| c.round);
    let new = old + 1;
    rt.update(|st, _| find(st).unwrap().round = new);
    let sent = Page {
        topics: vec![serde_json::from_value(started(500, "hi", 1_900_000_000_000)).unwrap()],
        next_before: None,
        total: None,
        standing: None,
        unread: None,
        threads: vec![],
        marked: vec![],
    };
    rt.update(|st, _| {
        landed(st, &place, None, new, Ok(sent.clone()), Proof::default());
        landed(
            st,
            &place,
            None,
            old,
            Ok(Page {
                topics: vec![],
                next_before: None,
                total: None,
                standing: None,
                unread: None,
                threads: vec![],
                marked: vec![],
            }),
            Proof::default(),
        );
    });
    let ids = channel(&mut rt, |c| c.rows.iter().map(|r| r.id).collect::<Vec<_>>());
    assert_eq!(ids, [500]);
}

fn pick_role(rt: &mut Runtime<State>, letters: &str, role: &str) {
    typed(rt, &format!("@{letters}"));
    crate::ui_tests::tap(rt, &format!("choice-{role}"));
    rt.frame(1.0 / 60.0);
}

fn copy_role(rt: &mut Runtime<State>, letters: &str, role: &str) {
    typed(rt, &format!("@{letters}"));
    crate::ui_tests::tap(rt, &format!("copy-{role}"));
    rt.frame(1.0 / 60.0);
}

/// Opens `row`, writes into its box with `write`, sends it, and gives what was sent.
fn sends(row: &str, write: impl FnOnce(&mut Runtime<State>)) -> Value {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, row);
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    write(&mut rt);
    typed(&mut rt, "look");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.sending),
    );
    let mut all = sent(&fake);
    assert_eq!(all.len(), 1, "{all:?}");
    all.remove(0)
}

// "Where a new thread goes": the request sent for each row.

#[test]
fn a_piece_of_work_sends_work_with_tags_and_cc_and_no_to() {
    let body = sends("channel-identities", |rt| {
        pick_role(rt, "sur", "surveyor");
        copy_role(rt, "fly", "flywheel");
    });
    assert_eq!(
        body,
        json!({
            "text": "@surveyor cc @flywheel look",
            "work": "identities", "to": null, "tags": ["surveyor"],
            "files": [],
        })
    );
}

#[test]
fn general_and_no_tagged_role_sends_only_cc() {
    let body = sends("channel-general", |rt| copy_role(rt, "fly", "flywheel"));
    assert_eq!(
        body,
        json!({
            "text": "cc @flywheel look",
            "work": null, "to": null, "tags": [], "files": [],
        })
    );
}

#[test]
fn general_and_one_tagged_role_stays_in_general() {
    let body = sends("channel-general", |rt| pick_role(rt, "sur", "surveyor"));
    assert_eq!(
        body,
        json!({
            "text": "@surveyor look",
            "work": null, "to": null, "tags": ["surveyor"], "files": [],
        })
    );
}

#[test]
fn one_tagged_role_and_a_copy_sends_to_and_cc() {
    let body = sends("role-surveyor", |rt| copy_role(rt, "fly", "flywheel"));
    assert_eq!(
        body,
        json!({
            "text": "cc @flywheel look",
            "work": null, "to": "surveyor", "tags": [], "files": [],
        })
    );
}

#[test]
fn general_and_several_tagged_roles_sends_to_as_a_list() {
    let body = sends("channel-general", |rt| {
        pick_role(rt, "sur", "surveyor");
        pick_role(rt, "fly", "flywheel");
    });
    assert_eq!(
        body,
        json!({
            "text": "@surveyor @flywheel look",
            "work": null, "to": ["surveyor", "flywheel"], "tags": [], "files": [],
        })
    );
}

#[test]
fn each_box_starts_empty_with_its_places_empty_text() {
    let fake = Arc::new(Fake::console());
    let places = [
        ("channel-identities", "New thread in #identities"),
        ("channel-general", "New thread in General"),
        ("role-surveyor", "Message Surveyor"),
    ];
    for (row, empty_text) in places {
        let mut rt = opened(&fake, PHONE, row);
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
        assert_eq!(
            placeholder(&rt, "compose-text").as_deref(),
            Some(empty_text)
        );
        // An empty box has no message to send.
        crate::ui_tests::tap(&mut rt, "compose-text");
        rt.frame(1.0 / 60.0);
        press(&mut rt, Key::Enter);
        crate::ui_tests::tap(&mut rt, "compose-send");
        rt.frame(1.0 / 60.0);
        assert!(!channel(&mut rt, |c| c.sending));
    }
    assert!(sent(&fake).is_empty(), "{:?}", sent(&fake));
}

#[test]
fn an_empty_addressed_channel_box_sends_to_that_channel() {
    let body = sends("channel-identities", |_| {});
    assert_eq!(
        body,
        json!({
            "text": "look",
            "work": "identities", "to": null, "tags": [], "files": [],
        })
    );
}

#[test]
fn copy_is_reached_by_tab_and_pressed_by_space() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    rt.set_full_keyboard_access(true);
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    typed(&mut rt, "@sur");
    assert!(has(&rt, "copy-surveyor"));
    let mut reached = false;
    // Extra reply buttons are keyboard stops before the copy control.
    for _ in 0..30 {
        press(&mut rt, Key::Tab);
        let on = crate::ui_tests::on_screen(&rt)
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key);
        if on.as_deref() == Some("copy-surveyor") {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab never reached Copy");
    // A focused button is pressed by Space.
    press(&mut rt, Key::Text(" ".into()));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        channel(&mut rt, |c| c.draft.text().to_owned()),
        "cc @surveyor "
    );
}

#[test]
fn a_draft_is_kept_with_its_picks_after_leaving_the_page_and_after_a_relaunch() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-draft-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    crate::ui_tests::tap(&mut rt, "channel-identities");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    pick_role(&mut rt, "sur", "surveyor");
    typed(&mut rt, "not yet");
    let want = |c: &Channel| (c.draft.text().to_owned(), c.draft.new_thread());
    let before = channel(&mut rt, want);
    assert_eq!(before.0, "@surveyor not yet");

    // Leaving the page and coming back.
    crate::ui_tests::tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "channel"));
    crate::ui_tests::tap(&mut rt, "channel-identities");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    assert_eq!(channel(&mut rt, want), before);
    assert_eq!(before.1.tags, ["surveyor"]);
    assert_eq!(before.1.work.as_deref(), Some("identities"));

    // Another place keeps its own.
    crate::ui_tests::tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "channel-general");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
    drop(rt);

    // A new launch.
    let mut rt = runtime(&fake, rune::prefs::Prefs::at(&file), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    crate::ui_tests::tap(&mut rt, "channel-identities");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    assert_eq!(channel(&mut rt, want), before);
    std::fs::remove_dir_all(&dir).ok();
}

// A send that got no answer (D-298-1).

/// The stamp of a stored row that must count as made by the send: year 2096, later than any
/// `since` the app takes. A constant, not the clock plus a margin, so how long the test
/// takes, or the clock moving, cannot put the row before the send.
const AFTER_THE_SEND: i64 = 4_000_000_000_000;

/// Sends "hi" from the eval page with the answer to the write lost.
fn lost_send(stored: bool, list: Vec<Value>) -> (Arc<Fake>, Runtime<State>) {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    fake.lose_writes(stored);
    if stored {
        let body = json!({ "topics": list }).to_string();
        fake.after_write(
            "POST /api/topics",
            EVAL,
            crate::fixtures::topics::page(&body, "work=eval"),
        );
    } else {
        serve_eval(&fake, list);
    }
    compose_and_send(&mut rt, "hi");
    (fake, rt)
}

fn settled(st: &State) -> bool {
    st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Channel(c) if !c.sending && !c.checking()))
}

#[test]
fn lost_answer_after_bare_forward_checks_general() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    rt.update(|st, _| {
        open_bare(
            st,
            Place::Channel(
                topics::Channel::Work("identities".into()),
                "Identities".into(),
            ),
        );
        find(st).unwrap().draft.append("forwarded message");
    });
    until(&mut rt, ready);
    fake.lose_writes(true);
    let mut stored = started(500, "forwarded message", AFTER_THE_SEND);
    stored["work"] = Value::Null;
    stored["subscribers"] = json!(["owner", "triage", "surveyor"]);
    let body = json!({"topics": [stored]}).to_string();
    fake.after_write(
        "POST /api/topics",
        "/api/topics?general=1&state=any&order=started",
        crate::fixtures::topics::page(&body, "general=1"),
    );
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, settled);
    let posts = sent(&fake);
    assert_eq!(posts.len(), 1);
    assert!(posts[0]["work"].is_null());
    assert!(
        !texts(&rt).contains(&"This may not have sent.".to_owned()),
        "stored General post was not found; Send again is offered"
    );
}

#[test]
fn lost_answer_for_bare_single_role_checks_direct() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, MAC, "channel-general");
    rt.update(|st, _| {
        open_bare(
            st,
            Place::Channel(topics::Channel::General, "General".into()),
        )
    });
    until(&mut rt, ready);
    fake.lose_writes(true);
    let stored = started(501, "@surveyor hi", AFTER_THE_SEND);
    fake.after_write(
        "POST /api/topics",
        "/api/direct/surveyor",
        json!({"topics": [stored], "next_before": null}).to_string(),
    );
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    pick_role(&mut rt, "sur", "surveyor");
    typed(&mut rt, "hi");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, settled);
    let posts = sent(&fake);
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["to"], "surveyor");
    assert!(
        !texts(&rt).contains(&"This may not have sent.".to_owned()),
        "stored Direct post was not found; Send again is offered"
    );
}

#[test]
fn lost_unaddressed_send_finds_triage_direct() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    rt.update(|st, _| {
        open_bare(
            st,
            Place::Channel(
                topics::Channel::Work("identities".into()),
                "Identities".into(),
            ),
        );
        find(st).unwrap().draft.append("unaddressed message");
    });
    until(&mut rt, ready);
    fake.lose_writes(true);
    let mut stored = started(502, "unaddressed message", AFTER_THE_SEND);
    stored["work"] = Value::Null;
    fake.after_write(
        "POST /api/topics",
        "/api/topics?general=1&state=any&order=started",
        json!({"topics": [], "next_before": null}).to_string(),
    );
    fake.after_write(
        "POST /api/topics",
        "/api/topics?state=any&order=started",
        json!({"topics": [stored], "next_before": null}).to_string(),
    );
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, settled);
    assert_eq!(sent(&fake).len(), 1);
    assert!(
        !texts(&rt).contains(&"This may not have sent.".to_owned()),
        "stored triage Direct post was not found"
    );
}

#[test]
fn unaddressed_send_does_not_match_a_post_in_another_channel() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    rt.update(|st, _| {
        open_bare(
            st,
            Place::Channel(
                topics::Channel::Work("identities".into()),
                "Identities".into(),
            ),
        );
        find(st).unwrap().draft.append("unaddressed message");
    });
    until(&mut rt, ready);
    fake.lose_writes(true);
    let stored = started(502, "unaddressed message", AFTER_THE_SEND);
    fake.after_write(
        "POST /api/topics",
        "/api/topics?general=1&state=any&order=started",
        json!({"topics": [], "next_before": null}).to_string(),
    );
    fake.after_write(
        "POST /api/topics",
        "/api/topics?state=any&order=started",
        json!({"topics": [stored], "next_before": null}).to_string(),
    );
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, settled);
    assert!(
        texts(&rt).contains(&"This may not have sent.".to_owned()),
        "another channel's post must not clear the draft"
    );
}

#[test]
fn lost_answer_for_picked_channel_checks_the_destination() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    fake.lose_writes(true);
    let mut stored = started(500, "#identities hi", AFTER_THE_SEND);
    stored["work"] = "identities".into();
    let body = json!({ "topics": [stored] }).to_string();
    fake.after_write(
        "POST /api/topics",
        "/api/topics?work=identities&state=any&order=started",
        crate::fixtures::topics::page(&body, "work=identities"),
    );
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "#iden");
    crate::ui_tests::tap(&mut rt, "choice-identities");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "hi");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, settled);
    let posts = sent(&fake);
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0]["work"], "identities");
    assert_eq!(posts[0]["text"], "#identities hi");
    assert!(
        !texts(&rt).contains(&"This may not have sent.".to_owned()),
        "stored destination post was not found"
    );
}

#[test]
fn lost_answer_for_general_checks_general() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    fake.lose_writes(true);
    let mut stored = started(501, "#general @surveyor hi", AFTER_THE_SEND);
    stored["work"] = Value::Null;
    stored["subscribers"] = json!(["owner", "triage", "surveyor"]);
    let body = json!({"topics": [stored]}).to_string();
    fake.after_write(
        "POST /api/topics",
        "/api/topics?general=1&state=any&order=started",
        crate::fixtures::topics::page(&body, "general=1"),
    );
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "#gen");
    crate::ui_tests::tap(&mut rt, "choice-general");
    rt.frame(1.0 / 60.0);
    pick_role(&mut rt, "sur", "surveyor");
    typed(&mut rt, "hi");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, settled);
    assert_eq!(sent(&fake).len(), 1);
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
}

#[test]
fn picked_destination_survives_a_changed_draft_and_restart() {
    let fake = Arc::new(Fake::console());
    let dir = std::env::temp_dir().join(format!("yard-unsure-destination-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("prefs.json");
    let mut prefs = rune::prefs::Prefs::at(&file);
    prefs.set("origin", KEPT).unwrap();
    serve_eval(&fake, vec![]);
    let mut rt = runtime(&fake, prefs, PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    fake.lose_writes(true);
    let destination = "/api/topics?work=identities&state=any&order=started";
    let mut stored = started(500, "#identities hi", AFTER_THE_SEND);
    stored["work"] = "identities".into();
    let body = json!({ "topics": [stored] }).to_string();
    fake.after_write(
        "POST /api/topics",
        destination,
        crate::fixtures::topics::page(&body, "work=identities"),
    );
    fake.hold_reads(destination);
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "#iden");
    crate::ui_tests::tap(&mut rt, "choice-identities");
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "hi");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, |st| {
        crate::prefs::get::<Value>(&st.prefs, "unsure:draft:work:eval").is_some()
    });
    crate::ui_tests::tap(&mut rt, "compose-text");
    press(&mut rt, Key::End);
    typed(&mut rt, " #eval");
    crate::ui_tests::tap(&mut rt, "choice-eval");
    rt.frame(1.0 / 60.0);
    let edited = channel(&mut rt, |c| c.draft.text().to_owned());
    assert_eq!(
        channel(&mut rt, |c| c.draft.new_thread().work),
        Some("eval".into())
    );
    drop(rt);
    fake.release_reads();
    let mut rt = runtime(&fake, rune::prefs::Prefs::at(&file), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| ready(st) && settled(st));
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), edited);
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(sent(&fake).len(), 1);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn older_uncertain_send_without_destination_recovers_on_the_open_page() {
    let fake = Arc::new(Fake::console());
    serve_eval(&fake, vec![started(500, "hi", AFTER_THE_SEND)]);
    let mut rt = opened(&fake, PHONE, "channel-eval");
    rt.update(|st, _| {
        crate::prefs::set(
            &mut st.prefs,
            "unsure:draft:work:eval",
            &json!({"text":"hi", "since":1}),
        )
        .unwrap();
    });
    crate::ui_tests::tap(&mut rt, "back");
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| ready(st) && settled(st));
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert!(read(&mut rt, |st| crate::prefs::get::<Value>(
        &st.prefs,
        "unsure:draft:work:eval"
    )
    .is_none()));
}

#[test]
fn a_send_lost_after_yardd_stored_it_clears_the_draft_and_shows_one_post() {
    let (fake, mut rt) = lost_send(true, vec![started(500, "hi", AFTER_THE_SEND)]);
    until(&mut rt, |st| {
        settled(st)
            && st
                .screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if c.rows.iter().any(|r| r.id == 500)))
    });
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 1);
    assert_eq!(sent(&fake).len(), 1, "nothing is sent again");
}

#[test]
fn a_send_lost_before_yardd_stored_it_keeps_the_draft_under_a_line_and_sends_again_on_a_press() {
    let (fake, mut rt) = lost_send(false, vec![]);
    until(&mut rt, settled);
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi");
    assert!(sent(&fake).is_empty());
    // Send is offered again, and only a press sends.
    fake.answer_writes(200, r#"{"ok":true}"#);
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, settled);
    assert_eq!(sent(&fake).len(), 1);
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
}

#[test]
fn an_identical_post_from_before_the_send_does_not_count() {
    let (_fake, mut rt) = lost_send(false, vec![started(400, "hi", 1_000_000_000_000)]);
    until(&mut rt, settled);
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi");
}

/// A lost send of `long` (over 600 bytes), stored or not, whose list row is cut at 600 bytes
/// and whose thread's root says `root`.
fn lost_long(long: &str, root: &str) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    fake.lose_writes(true);
    let full = long.to_owned();
    let mut row = started(500, &full, AFTER_THE_SEND);
    row["root_text"] = full[..600].into();
    row["root_more"] = true.into();
    let body = json!({ "topics": [row] }).to_string();
    fake.after_write(
        "POST /api/topics",
        EVAL,
        crate::fixtures::topics::page(&body, "work=eval"),
    );
    let mut thread: Value = serde_json::from_str(crate::fixtures::thread::THREADS[0].1).unwrap();
    thread["id"] = 500.into();
    thread["posts"][0]["text"] = root.into();
    fake.serve("/api/topics/500", thread.to_string());
    compose_and_send(&mut rt, long);
    rt
}

#[test]
fn a_cut_row_whose_whole_text_is_the_drafts_counts_as_sent() {
    let long = "a".repeat(700);
    let mut rt = lost_long(&long, &long);
    until(&mut rt, settled);
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
    assert!(!texts(&rt).contains(&"This may not have sent.".to_owned()));
}

#[test]
fn a_post_with_the_same_first_600_bytes_but_another_end_is_not_the_send() {
    let long = "a".repeat(700);
    let other = format!("{}b", "a".repeat(699));
    let mut rt = lost_long(&long, &other);
    until(&mut rt, settled);
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), long);
}

#[test]
fn a_read_back_that_fails_keeps_the_draft_without_send_and_tries_on_the_next_refresh() {
    let fake = Arc::new(Fake::console());
    let mut rt = eval_page(&fake);
    fake.fall_silent();
    compose_and_send(&mut rt, "hi");
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if !c.sending && c.fresh.is_none() && c.unsure.is_some())
        })
    });
    assert!(texts(&rt).contains(&"This may not have sent.".to_owned()));
    assert!(channel(&mut rt, |c| c.checking()), "Send is not offered");
    // iPhone's Send is an arrow: held, it is dimmed rather than saying "Checking".
    assert!(
        crate::ui_tests::on_screen(&rt)
            .iter()
            .any(|e| e.key.as_deref() == Some("compose-send") && e.disabled)
    );
    crate::ui_tests::tap(&mut rt, "compose-send");
    rt.frame(1.0 / 60.0);
    assert!(!channel(&mut rt, |c| c.sending), "a press does nothing");
    // yardd answers again; the next refresh reads back.
    fake.come_back();
    rt.update(|st, _| {
        tick(st);
    });
    until(&mut rt, settled);
    assert!(!channel(&mut rt, |c| c.checking()), "Send is offered again");
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi");
    assert!(sent(&fake).is_empty(), "nothing is sent without a press");
}

// Files on a new thread, and where a drop goes (ticket 21; Amendment D-320-1).

fn png() -> Vec<u8> {
    crate::pictures::tests::picture(4, 4, false, ::image::ImageFormat::Png)
}

/// A file of 100 bytes on disk, in a folder of its own.
fn on_disk(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("yard-drop-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("note.txt");
    std::fs::write(&path, [7_u8; 100]).unwrap();
    path
}

fn centre(rt: &Runtime<State>, key: &str) -> (f32, f32) {
    let [x, y, w, h] = crate::ui_tests::rect(rt, key);
    (x + w / 2.0, y + h / 2.0)
}

/// Drops `path` on the middle of the element keyed `key`.
fn drop_on(rt: &mut Runtime<State>, path: &std::path::Path, key: &str) {
    let at = centre(rt, key);
    drop_at(rt, path, at);
}

fn drop_at(rt: &mut Runtime<State>, path: &std::path::Path, at: (f32, f32)) {
    rt.drop_files(vec![path.to_owned()], Some(at));
    // A drop lands on the frame after the one that aims it.
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

/// How many files the channel's box and thread 10's reply box hold.
fn held(rt: &mut Runtime<State>) -> (usize, usize) {
    let mut out = (0, 0);
    rt.update(|st, _| {
        out.0 = files(st).map_or(0, |(_, l)| l.len());
        out.1 = super::super::thread::files(st, 10).map_or(0, |(_, l)| l.len());
    });
    out
}

fn open_thread_10(rt: &mut Runtime<State>) {
    rt.update(|st, _| super::super::thread::open(st, KEPT.into(), 10, "Opened".into()));
    until(rt, |st| matches!(st.top(), Screen::Thread(_)));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_new_thread_with_a_pasted_image_uploads_it_on_send_then_starts_with_its_id() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    let image = rune::ClipboardImage::from_png(png()).unwrap();
    rt.paste_content(rune::ClipboardContent::new("").with_image(image));
    rt.frame(1.0 / 60.0);
    assert_eq!(
        crate::ui::attach::thumb::named(&rt, 0).as_deref(),
        Some("Image, pasted-1.png")
    );
    assert!(fake.uploads().is_empty(), "nothing goes until Send");
    typed(&mut rt, "look");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.sending),
    );
    assert_eq!(fake.uploads().len(), 1);
    assert_eq!(fake.uploads()[0].1, "pasted-1.png");
    let url = &fake.uploads()[0].0;
    assert!(url.ends_with("/api/files?unnamed=1"), "{url}");
    let all = sent(&fake);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0]["files"], json!([101]));
    assert_eq!(held(&mut rt), (0, 0), "the file leaves the draft once sent");
}

#[test]
fn an_upload_refused_for_sign_in_retries_the_send_after_sign_in() {
    let fake = Arc::new(Fake::console());
    fake.answer_auth(
        "/auth/login/options",
        200,
        r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#,
    );
    fake.answer_auth(
        "/auth/login",
        200,
        r#"{"ok":true,"text":"Signed in","token":"tok-1","expires_at":1}"#,
    );
    fake.answer_uploads(Some((401, r#"{"ok":false,"error":"sign_in"}"#)));
    let mut rt = opened(&fake, PHONE, "channel-identities");
    rt.update(|st, _| st.passkey = Arc::new(crate::fixtures::Passkeys::signing()));
    crate::ui_tests::tap(&mut rt, "compose-text");
    let image = rune::ClipboardImage::from_png(png()).unwrap();
    rt.paste_content(rune::ClipboardContent::new("").with_image(image));
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "look");
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, |st| st.signin.open);
    assert!(sent(&fake).is_empty());
    fake.answer_uploads(None);
    crate::ui_tests::tap(&mut rt, "signin-go");
    until(&mut rt, |_| sent(&fake).len() == 1);
    assert_eq!(fake.uploads().len(), 2);
    assert_eq!(sent(&fake)[0]["files"], json!([102]));
}

#[test]
fn renaming_a_channel_while_uploading_does_not_leave_the_composer_sending() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, MAC, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    let image = rune::ClipboardImage::from_png(png()).unwrap();
    rt.paste_content(rune::ClipboardContent::new("").with_image(image));
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "look");
    fake.hold_uploads();
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| matches!(s, Screen::Channel(c) if c.files.first().is_some_and(|a| matches!(a.up(), attach::Up::Going(n) if n > 0))))
    });
    crate::ui_tests::tap(&mut rt, "channel-more");
    crate::ui_tests::tap(&mut rt, "channel-settings");
    rt.update(|st, _| {
        if let Screen::NewChannel(s) = st.top_mut() {
            s.name.text = "New identities".into();
        }
    });
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "channel-save");
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| matches!(s, Screen::Channel(c) if matches!(&c.place, Place::Channel(topics::Channel::Work(slug), name) if slug == "identities" && name == "New identities")))
    });
    fake.release_uploads();
    until(&mut rt, |_| sent(&fake).len() == 1);
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| matches!(s, Screen::Channel(c) if matches!(&c.place, Place::Channel(topics::Channel::Work(slug), _) if slug == "identities") && !c.sending && c.draft.text().is_empty()))
    });
}

#[test]
fn a_send_finishing_under_a_direct_page_leaves_its_channel_editable() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    crate::ui_tests::tap(&mut rt, "compose-text");
    let image = rune::ClipboardImage::from_png(png()).unwrap();
    rt.paste_content(rune::ClipboardContent::new("").with_image(image));
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "look");
    fake.hold_uploads();
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| matches!(s, Screen::Channel(c) if c.files.first().is_some_and(|a| matches!(a.up(), attach::Up::Going(n) if n > 0))))
    });
    open_thread_10(&mut rt);
    rt.update(|st, _| super::super::sheet::open_from_thread(st, "flywheel"));
    rt.update(|st, _| super::open_over(st, Place::Role("flywheel".into())));
    fake.release_uploads();
    until(&mut rt, |_| sent(&fake).len() == 1);
    for _ in 0..3 {
        rt.update(|st, _| super::super::back(st));
        rt.frame(1.0 / 60.0);
    }
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if !c.sending && c.draft.text().is_empty()),
    );
    crate::ui_tests::tap(&mut rt, "compose-text");
    typed(&mut rt, "again");
    assert!(has(&rt, "compose-send"));
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, |_| sent(&fake).len() == 2);
}

#[test]
fn a_drop_goes_to_the_box_under_it_else_the_open_thread_s_else_the_channel_s() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, "channel-identities");
    let path = on_disk("wide");
    // Only the channel's box is on screen: a drop anywhere goes to it.
    drop_on(&mut rt, &path, "home");
    assert_eq!(held(&mut rt), (1, 0));
    // With a thread open beside it, a drop on no box goes to the thread's, even with the
    // channel's box focused.
    open_thread_10(&mut rt);
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    drop_on(&mut rt, &path, "home");
    assert_eq!(held(&mut rt), (1, 1));
    // On a box, it goes to that box.
    drop_on(&mut rt, &path, "compose-foot");
    assert_eq!(held(&mut rt), (2, 1));
    drop_on(&mut rt, &path, "reply-box");
    assert_eq!(held(&mut rt), (2, 2));
    assert!(fake.uploads().is_empty(), "nothing goes until Send");
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[test]
fn on_the_phone_a_drop_goes_to_the_screen_on_top() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    let path = on_disk("phone");
    open_thread_10(&mut rt);
    drop_at(&mut rt, &path, (195.0, 300.0));
    assert_eq!(held(&mut rt), (0, 1));
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[test]
fn a_drop_with_no_box_on_screen_attaches_nothing_and_says_so_for_four_seconds() {
    let fake = Arc::new(Fake::console());
    let mut rt = home(&fake, PHONE);
    let path = on_disk("home");
    drop_at(&mut rt, &path, (195.0, 300.0));
    assert!(texts(&rt).contains(&attach::NO_BOX.to_owned()));
    rt.frame(3.9);
    assert!(has(&rt, "notice"));
    rt.frame(0.2);
    rt.frame(1.0 / 60.0);
    assert!(!has(&rt, "notice"));
    std::fs::remove_dir_all(path.parent().unwrap()).ok();
}

#[test]
fn pasted_files_attach_up_to_ten_and_the_rest_are_refused_with_a_notice() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    let dir = on_disk("paste").parent().unwrap().to_owned();
    let paths: Vec<_> = (1..=12)
        .map(|i| {
            let p = dir.join(format!("f{i}.txt"));
            std::fs::write(&p, b"x").unwrap();
            p
        })
        .collect();
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    rt.paste_content(rune::ClipboardContent::new("").with_files(paths));
    rt.frame(1.0 / 60.0);
    assert_eq!(held(&mut rt), (10, 0));
    assert!(texts(&rt).contains(&"At most 10 files go on a post.".to_owned()));
    assert_eq!(
        channel(&mut rt, |c| c.draft.text().to_owned()),
        "",
        "no path is typed"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// A new thread "hi" with a pasted image, sent from the eval page while the upload is held
/// half sent, and the channel left before the upload ends.
fn left_while_sending(fake: &Arc<Fake>) -> Runtime<State> {
    left_while_sending_on(fake, PHONE)
}

fn left_while_sending_on(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    serve_eval(fake, vec![]);
    let mut rt = opened(fake, size, "channel-eval");
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    press(&mut rt, Key::End);
    let image = rune::ClipboardImage::from_png(png()).unwrap();
    rt.paste_content(rune::ClipboardContent::new("").with_image(image));
    rt.frame(1.0 / 60.0);
    typed(&mut rt, "hi");
    fake.hold_uploads();
    crate::ui_tests::tap(&mut rt, "compose-send");
    until(&mut rt, |st| {
        st.screens.iter().any(|(_, s)| {
            matches!(s, Screen::Channel(c) if c.files.first().is_some_and(|a| matches!(a.up(), attach::Up::Going(n) if n > 0)))
        })
    });
    if size == PHONE {
        crate::ui_tests::tap(&mut rt, "back");
        until(&mut rt, |st| matches!(st.top(), Screen::Home(_)));
    } else {
        crate::ui_tests::tap(&mut rt, "channel-identities");
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Channel(c) if c.place.key() == "draft:work:identities"),
        );
    }
    rt
}

#[test]
fn reopening_during_send_keeps_newer_draft() {
    let fake = Arc::new(Fake::console());
    let mut rt = left_while_sending(&fake);
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    crate::ui_tests::tap(&mut rt, "compose-text");
    press(&mut rt, Key::End);
    typed(&mut rt, " newer");
    let before = channel(&mut rt, |c| c.draft.text().to_owned());
    assert_eq!(before, "hi newer");
    let saved = read(&mut rt, |st| {
        crate::prefs::get::<Value>(&st.prefs, "draft:work:eval")
    });
    assert!(saved.is_some());
    fake.release_uploads();
    until(&mut rt, |st| {
        crate::prefs::get::<Value>(&st.prefs, &attach::key("draft:work:eval")).is_none()
    });
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), before);
    assert_eq!(
        read(&mut rt, |st| crate::prefs::get::<Value>(
            &st.prefs,
            "draft:work:eval"
        )),
        saved
    );
}

#[test]
fn newer_text_and_file_survive_an_earlier_send_on_phone_and_mac() {
    for size in [PHONE, MAC] {
        let fake = Arc::new(Fake::console());
        let mut rt = left_while_sending_on(&fake, size);
        crate::ui_tests::tap(&mut rt, "channel-eval");
        rt.frame(1.0 / 60.0);
        until(&mut rt, ready);
        crate::ui_tests::tap(&mut rt, "compose-text");
        press(&mut rt, Key::End);
        typed(&mut rt, " later");
        let image = rune::ClipboardImage::from_png(png()).unwrap();
        rt.paste_content(rune::ClipboardContent::new("").with_image(image));
        rt.frame(1.0 / 60.0);
        assert_eq!(held(&mut rt).0, 2);
        let saved = read(&mut rt, |st| {
            crate::prefs::get::<Value>(&st.prefs, "draft:work:eval")
        });
        assert!(saved.is_some());
        fake.release_uploads();
        until(&mut rt, |st| {
            st.screens
                .iter()
                .any(|(_, s)| matches!(s, Screen::Channel(c) if !c.sending && c.files.len() == 1))
        });
        assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "hi later");
        assert_eq!(
            read(&mut rt, |st| crate::prefs::get::<Value>(
                &st.prefs,
                "draft:work:eval"
            )),
            saved
        );
        assert_eq!(held(&mut rt).0, 1);
        let saved_files = read(&mut rt, |st| {
            crate::prefs::get::<Value>(&st.prefs, &attach::key("draft:work:eval"))
        })
        .unwrap();
        assert_eq!(saved_files.as_array().unwrap().len(), 1);
    }
}

#[test]
fn a_thread_that_went_while_its_channel_was_closed_leaves_no_draft_to_send_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = left_while_sending(&fake);
    fake.release_uploads();
    until(&mut rt, |st| {
        crate::prefs::get::<Value>(&st.prefs, &attach::key("draft:work:eval")).is_none()
    });
    assert_eq!(sent(&fake).len(), 1);
    assert_eq!(
        read(&mut rt, |st| crate::prefs::get::<Value>(
            &st.prefs,
            "draft:work:eval"
        )),
        None
    );
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    until(&mut rt, ready);
    assert_eq!(held(&mut rt), (0, 0), "the file left with the post");
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
}

#[test]
fn a_thread_with_no_answer_while_its_channel_was_closed_is_read_back_when_it_opens() {
    let fake = Arc::new(Fake::console());
    let at = now_ms() + 60_000;
    serve_eval(&fake, vec![]);
    let body = json!({ "topics": [started(500, "hi", at)] }).to_string();
    fake.lose_writes(true);
    fake.after_write(
        "POST /api/topics",
        EVAL,
        crate::fixtures::topics::page(&body, "work=eval"),
    );
    let mut rt = left_while_sending(&fake);
    fake.release_uploads();
    until(&mut rt, |st| {
        crate::prefs::get::<Value>(&st.prefs, "unsure:draft:work:eval").is_some()
    });
    assert_eq!(
        read(&mut rt, |st| crate::prefs::get::<Value>(
            &st.prefs,
            &attach::key("draft:work:eval")
        )
        .unwrap()[0]["id"]
            .clone()),
        json!(101),
        "the id of the upload is kept with its file"
    );
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| {
        ready(st)
            && settled(st)
            && crate::prefs::get::<Value>(&st.prefs, "unsure:draft:work:eval").is_none()
    });
    assert_eq!(
        held(&mut rt),
        (0, 0),
        "it was there: the file left the draft"
    );
    assert_eq!(channel(&mut rt, |c| c.draft.text().to_owned()), "");
    assert_eq!(sent(&fake).len(), 1, "nothing is sent again");
}

/// t-1255: while a pop slides, the leaving channel is drawn but off the stack, and Rune calls
/// the focused box's edit hook as focus moves to the screen below. The hook must not assume
/// its channel is open.
#[test]
fn the_box_edit_hook_survives_its_channel_sliding_off_the_stack() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, "channel-identities");
    // The tests' stack finishes a pop at once; the app's slides.
    rt.update(|st, _| {
        st.nav
            .set_transition_duration(rune_kit::shell::DEFAULT_TRANSITION_SECS)
    });
    crate::ui_tests::tap(&mut rt, "compose-text");
    rt.frame(1.0 / 60.0);
    rt.update(|st, _| crate::ui::back(st));
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
}

/// t-1255: the box's edit hook gives nothing, and does not panic, with no channel open.
#[test]
fn the_box_edit_hook_is_none_with_no_channel_open() {
    let mut rt = crate::ui_tests::home_ready(crate::ui_tests::PHONE);
    assert!(edit(&mut rt.state).is_none());
}

/// The ids of the rows of 1 to 300 that are built.
fn built(rt: &Runtime<State>) -> Vec<u64> {
    rt.elements()
        .iter()
        .filter_map(|e| e.key.as_deref()?.strip_prefix("row-entry-")?.parse().ok())
        .collect()
}

fn three_hundred() -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    fake.serve(EVAL, many(300));
    let mut rt = opened(&fake, PHONE, "channel-eval");
    frames(&mut rt, 60);
    assert_eq!(channel(&mut rt, |c| c.rows.len()), 300);
    rt
}

fn frames(rt: &mut Runtime<State>, n: usize) {
    for _ in 0..n {
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn only_the_rows_near_the_screen_are_built_at_the_foot_and_scrolled_up() {
    let mut rt = three_hundred();
    let foot = built(&rt);
    assert!(foot.len() < 40 && foot.contains(&300), "{foot:?}");
    for _ in 0..40 {
        rt.wheel(195.0, 400.0, 600.0);
        frames(&mut rt, 4);
    }
    let up = built(&rt);
    assert!(up.len() < 40 && up.iter().all(|id| *id < 280), "{up:?}");
}

#[test]
fn the_step_button_goes_to_an_unread_thread_whose_row_is_not_built() {
    let mut rt = three_hundred();
    assert!(!built(&rt).contains(&1));
    crate::ui_tests::tap(&mut rt, "new-replies");
    frames(&mut rt, 90);
    assert_eq!(channel(&mut rt, |c| c.stepped), Some(1));
    let [_, y, _, h] = crate::ui_tests::element(&rt, "entry-1").unwrap().rect;
    assert!(y >= 0.0 && y + h <= PHONE.1, "{y} {h}");
}

#[test]
fn keyboard_moves_go_through_every_loaded_thread_in_order() {
    let mut rt = three_hundred();
    rt.set_full_keyboard_access(true);
    let mut reached = Vec::new();
    for _ in 0..320 {
        rt.key(rune::KeyEvent {
            key: Key::Tab,
            mods: rune::Mods {
                shift: true,
                ..Default::default()
            },
        });
        frames(&mut rt, 2);
        let on = rt.elements().into_iter().find(|e| e.focused);
        let id = on.and_then(|e| e.key?.strip_prefix("replies-")?.parse::<u64>().ok());
        reached.extend(id);
        if reached.last() == Some(&1) {
            break;
        }
    }
    assert_eq!(reached, (1..=300).rev().collect::<Vec<u64>>());
}

/// The threads whose reply buttons the accessibility tree holds, in reading order.
fn read_aloud(rt: &Runtime<State>) -> Vec<u64> {
    let tree = rt.accessibility_tree();
    let nodes: std::collections::HashMap<_, _> = tree.nodes.iter().map(|(id, n)| (id, n)).collect();
    let mut left = vec![tree.tree.as_ref().expect("a whole tree").root];
    let mut order = Vec::new();
    while let Some(node) = left.pop().and_then(|id| nodes.get(&id)) {
        let reply = node.author_id().and_then(|k| k.strip_prefix("replies-"));
        order.extend(reply.and_then(|id| id.parse::<u64>().ok()));
        left.extend(node.children().iter().rev());
    }
    order
}

/// A VoiceOver swipe moves to the neighbouring element of the tree, and Rune then asks
/// that element to scroll into view and take focus (its iOS adapter's `focus_actions`).
#[test]
fn voiceover_swipes_reach_every_loaded_row_past_the_built_ones() {
    use rune::rune_a11y::Action;
    let mut rt = three_hundred();
    let swipe = |rt: &mut Runtime<State>, to: u64| {
        let key = format!("replies-{to}");
        assert!(rt.accessibility_action(&key, Action::ScrollIntoView, None));
        rt.accessibility_action(&key, Action::Focus, None);
        frames(rt, 4);
    };
    assert!(!read_aloud(&rt).contains(&1));
    swipe(&mut rt, 300);
    // Back through the list to the oldest thread, then forward again.
    for (from, to) in (2..=300).rev().map(|n| (n, n - 1)) {
        let order = read_aloud(&rt);
        let at = order.iter().position(|&id| id == from).expect("focused");
        assert_eq!(at.checked_sub(1).map(|i| order[i]), Some(to), "{order:?}");
        swipe(&mut rt, to);
    }
    for (from, to) in (1..300).map(|n| (n, n + 1)) {
        let order = read_aloud(&rt);
        let at = order.iter().position(|&id| id == from).expect("focused");
        assert_eq!(order.get(at + 1), Some(&to), "{order:?}");
        swipe(&mut rt, to);
    }
}

#[test]
fn an_older_page_lands_above_without_moving_what_is_on_screen() {
    let fake = Arc::new(Fake::console());
    serve_two_pages(&fake, &many(35));
    let mut rt = opened(&fake, PHONE, "channel-eval");
    frames(&mut rt, 30);
    let top = |rt: &Runtime<State>, key: &str| crate::ui_tests::element(rt, key).map(|e| e.rect[1]);
    let start = std::time::Instant::now();
    // Up to the top, a frame at a time, noting where the oldest thread of the newest page is
    // in the last frame before the older page lands.
    let mut before = None;
    let mut n = 0;
    while channel(&mut rt, |c| c.rows.len()) < 35 {
        before = top(&rt, "entry-6");
        if n % 4 == 0 {
            rt.wheel(195.0, 400.0, 600.0);
        }
        n += 1;
        frames(&mut rt, 1);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert!(start.elapsed().as_secs() < 20, "the top was never reached");
    }
    frames(&mut rt, 30);
    let after = top(&rt, "entry-6");
    let (before, after) = (
        before.expect("thread 6 was on screen"),
        after.expect("still is"),
    );
    assert!((after - before).abs() < 4.0, "{before} {after}");
}
