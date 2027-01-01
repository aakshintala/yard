//! Drawing a thread, its windows of posts, its reads and where the view sits.

use super::*;
use crate::ui_tests::header_space;

#[test]
fn thread_10_draws_markdown_day_lines_and_ticks_at_390_1200_and_1000() {
    for (size, name) in [
        (PHONE, "thread-390"),
        (WIDE, "thread-1200"),
        ((1000.0, 800.0), "thread-1000"),
    ] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        let words = texts(&rt);
        assert!(
            words.contains(&"#identities".to_owned()),
            "the place: {words:?}"
        );
        assert!(
            words
                .iter()
                .any(|w| w.starts_with("Thu 2 Dec") || w.contains("Dec 2026")),
            "a day line: {words:?}"
        );
        assert!(
            has(&rt, "day-10") && !has(&rt, "day-12"),
            "one day, one line"
        );
        assert!(
            has(&rt, "tick-10") && has(&rt, "tick-13"),
            "the owner's posts carry ticks"
        );
        assert!(!has(&rt, "tick-12"), "a role's post has none");
        // The table wraps and the code line scrolls inside the post: the post is no wider than
        // the column it sits in.
        let column = rect(&rt, "thread-posts");
        let body = rect(&rt, "body-14");
        assert!(body[0] >= column[0] && body[0] + body[2] <= column[0] + column[2] + 0.5);
        // The covered channel's owner mark samples a different shade on macOS.
        let drawing = if name == "thread-1000" && cfg!(target_os = "macos") {
            "thread-1000-macos"
        } else {
            name
        };
        compare(&mut rt, drawing);
    }
}

#[test]
fn two_posts_by_one_role_a_minute_apart_each_show_their_name_and_time() {
    let at = 1_796_209_800_000_i64;
    let name = crate::ui::home::name("surveyor");
    // The phone and the Mac, each in light and dark: the example the PR shows on all four.
    for (size, on) in [(PHONE, "phone"), (MAC, "mac")] {
        for dark in [false, true] {
            let shade = if dark { "dark" } else { "light" };
            let fake = Arc::new(Fake::console());
            let mut thread: serde_json::Value =
                serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap())
                    .unwrap();
            let first = thread["posts"][0].clone();
            let posts: Vec<_> = [(1_u64, at), (2, at + 60_000)]
                .into_iter()
                .map(|(id, at)| {
                    let mut post = first.clone();
                    post["id"] = id.into();
                    post["sender"] = "surveyor".into();
                    post["kind"] = "reply".into();
                    post["at"] = at.into();
                    post["text"] =
                        format!("Post {id}, the first paragraph.\n\nA second paragraph.").into();
                    post
                })
                .collect();
            thread["posts"] = posts.into();
            fake.serve("/api/topics/10", thread.to_string());
            let mut rt = opened(&fake, size, 10);
            rt.set_system_dark(dark);
            rt.frame(1.0 / 60.0);
            // Counted in the post column: on the Mac the rail lists the writer too.
            let column = rect(&rt, "thread-posts");
            let names = crate::ui_tests::on_screen(&rt)
                .into_iter()
                .filter(|e| !e.exiting && e.text.as_deref() == Some(name.as_str()))
                .filter(|e| e.rect[0] >= column[0] && e.rect[0] < column[0] + column[2])
                .count();
            assert_eq!(
                names,
                2,
                "{on} {shade}: each post shows its writer's name: {:?}",
                texts(&rt)
            );
            for post in [at, at + 60_000] {
                assert!(
                    texts(&rt).contains(&hm(post)),
                    "{on} {shade}: each post shows its time: {:?}",
                    texts(&rt)
                );
            }
            compare(&mut rt, &format!("thread-two-posts-{on}-{shade}"));
        }
    }
}

/// Thread 10 with `posts` in place of its own, each `(id, sender, kind, text, at)`.
fn thread_with(posts: &[(u64, &str, &str, &str, i64)]) -> Arc<Fake> {
    let fake = Arc::new(Fake::console());
    let mut thread: serde_json::Value =
        serde_json::from_str(crate::fixtures::thread::serve("/api/topics/10").unwrap()).unwrap();
    let first = thread["posts"][0].clone();
    let posts: Vec<_> = posts
        .iter()
        .map(|&(id, sender, kind, text, at)| {
            let mut post = first.clone();
            post["id"] = id.into();
            post["sender"] = sender.into();
            post["kind"] = kind.into();
            post["text"] = text.into();
            post["at"] = at.into();
            post
        })
        .collect();
    thread["posts"] = posts.into();
    fake.serve("/api/topics/10", thread.to_string());
    fake
}

#[test]
fn two_posts_by_the_owner_a_minute_apart_each_show_their_name_and_time() {
    let at = 1_796_209_800_000_i64;
    let fake = thread_with(&[
        (1, "owner", "reply", "Owner one.", at),
        (2, "owner", "reply", "Owner two.", at + 60_000),
    ]);
    let rt = opened(&fake, PHONE, 10);
    let name = crate::ui::home::name("owner");
    assert_eq!(
        texts(&rt).iter().filter(|t| **t == name).count(),
        2,
        "{:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt).contains(&hm(at)),
        "the first post's time: {:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt).contains(&hm(at + 60_000)),
        "the second post's time: {:?}",
        texts(&rt)
    );
}

#[test]
fn an_event_between_two_posts_by_one_writer_has_no_header_and_each_post_keeps_its_own() {
    let at = 1_796_209_800_000_i64;
    let fake = thread_with(&[
        (1, "surveyor", "reply", "Before the event.", at),
        (2, "yardd", "event", "Something happened.", at + 60_000),
        (3, "surveyor", "reply", "After the event.", at + 120_000),
    ]);
    let rt = opened(&fake, PHONE, 10);
    let name = crate::ui::home::name("surveyor");
    assert_eq!(
        texts(&rt).iter().filter(|t| **t == name).count(),
        2,
        "{:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt).contains(&"Something happened.".to_owned()),
        "{:?}",
        texts(&rt)
    );
    assert!(
        !texts(&rt).contains(&hm(at + 60_000)),
        "an event shows no time: {:?}",
        texts(&rt)
    );
}

#[test]
fn a_post_after_an_event_at_the_start_of_a_day_keeps_the_first_post_space_and_later_posts_get_16() {
    let at = 1_796_209_800_000_i64;
    let name = crate::ui::home::name("surveyor");
    // The event opens the day; the first ordinary post under the day line keeps 10 points.
    let fake = thread_with(&[
        (1, "yardd", "event", "Something happened.", at),
        (
            2,
            "surveyor",
            "reply",
            "The first post after it.",
            at + 60_000,
        ),
        (3, "surveyor", "reply", "A later post.", at + 120_000),
    ]);
    let rt = opened(&fake, PHONE, 10);
    assert_eq!(header_space(&rt, &name, 2), 10.0, "{:?}", texts(&rt));
    assert_eq!(header_space(&rt, &name, 3), 16.0, "{:?}", texts(&rt));
}

#[test]
fn a_wide_table_wraps_and_a_long_code_line_scrolls_sideways_inside_the_post() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    let column = rect(&rt, "thread-posts");
    let at = |rt: &Runtime<State>, part: &str| {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .filter(|e| !e.exiting)
            .find(|e| e.text.as_deref().is_some_and(|t| t.contains(part)))
            .unwrap_or_else(|| panic!("no text with {part}"))
            .rect
    };
    let right = column[0] + column[2];
    // The table's last column wraps inside the column, and the end of the code line is outside
    // it.
    let cell = at(&rt, "Why it matters to the change");
    assert!(
        cell[0] + cell[2] <= right,
        "the table's last column wraps: {cell:?}"
    );
    let part = "yard decision record";
    // The question card under it is tall: scroll the line into sight first.
    for _ in 0..20 {
        if at(&rt, part)[1] >= column[1] + 20.0 {
            break;
        }
        rt.wheel_xy(column[0] + 60.0, column[1] + 100.0, 0.0, 200.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }
    let before = at(&rt, part);
    assert!(before[0] + before[2] > right, "{part} is wider: {before:?}");
    let y = before[1] + before[3] / 2.0;
    let x = column[0] + 60.0;
    for _ in 0..4 {
        rt.wheel_xy(x, y, -200.0, 0.0);
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
    }
    let after = at(&rt, part);
    assert!(
        after[0] < before[0] - 100.0,
        "{part} moved left: {before:?} then {after:?}"
    );
    assert!(
        after[0] + after[2] <= right + 0.5,
        "the end of the line shows: {after:?}"
    );
    // The post, and the thread, did not move with it.
    assert_eq!(rect(&rt, "thread-posts"), column);
}

#[test]
fn a_role_post_is_drawn_in_full() {
    let fake = Arc::new(Fake::console());
    let rt = opened(&fake, PHONE, 10);
    let words = texts(&rt).join("\n");
    assert!(
        words.contains("A direct write to the record would be refused by the permission rules.")
    );
}

#[test]
fn the_newest_hundred_show_and_reaching_the_top_reveals_a_hundred_more_in_place() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/500", long(250));
    let mut rt = opened(&fake, PHONE, 500);
    assert!(has(&rt, "post-250") && has(&rt, "post-151") && !has(&rt, "post-150"));
    assert!(at_bottom(&rt), "it opens at the newest post");
    // Up to the top of the window.
    // Up to the top of the window, in one long throw.
    wheel_up(&mut rt, 100_000.0);
    assert!(
        has(&rt, "post-51") && !has(&rt, "post-50"),
        "a hundred more"
    );
    // The post that was at the top stays on screen.
    let held = rect(&rt, "post-151");
    let view = rect(&rt, "thread-posts");
    assert!(
        held[1] >= view[1] - 1.0 && held[1] < view[1] + view[3],
        "{held:?} in {view:?}"
    );
    // A refresh keeps the window.
    rt.update(|st, _| refresh(st, 500));
    until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
    assert!(has(&rt, "post-51") && !has(&rt, "post-50"));
    // Reaching the top again shows the rest.
    wheel_up(&mut rt, 100_000.0);
    assert!(has(&rt, "post-1"));
}

#[test]
fn older_posts_are_reached_when_the_newest_hundred_fit_the_view() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/500", long(130));
    // Tall enough for a hundred posts and more: nothing scrolls.
    let mut rt = opened(&fake, (390.0, 12_000.0), 500);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "post-130") && has(&rt, "post-31"));
    assert!(
        has(&rt, "post-1"),
        "the view is at the top, so the rest is shown"
    );
}

#[test]
fn a_read_that_lands_after_the_thread_was_closed_and_opened_again_changes_nothing() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    let stale: client::Thread = serde_json::from_str(&long(3)).unwrap();
    let old = read(&mut rt, |st| {
        (shown(st).unwrap().uid, shown(st).unwrap().seq)
    });
    rt.update(move |st, tx| {
        crate::ui::back(st);
        open(st, KEPT.into(), 10, "Again".into());
        // The first screen's read, answered late: its number is the new screen's first.
        let written = crate::ui::thread::menu::written(st, 10);
        landed(st, 10, old, Some(stale), written, tx);
        let t = find(st, 10).unwrap();
        assert!(
            !matches!(&t.read, Read::Ready(th) if th.id == 500),
            "stale posts replaced the new screen's"
        );
    });
    until(&mut rt, |st| {
        shown(st).is_some_and(|t| t.idle() && matches!(t.read, Read::Ready(_)))
    });
    assert!(has(&rt, "post-18"));
}

#[test]
fn a_thread_opened_again_while_the_last_slides_out_reads() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    // Slides, as they do in the app.
    rt.update(|st, _| {
        st.nav = rune_kit::NavigationStackState::new(0).with_transition_duration(0.3);
    });
    rt.update(|st, _| open(st, KEPT.into(), 10, "Opened".into()));
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    rt.frame(0.5);
    rt.update(|st, _| {
        crate::ui::back(st);
        open(st, KEPT.into(), 10, "Again".into());
        let threads = st
            .screens
            .iter()
            .filter(|(_, s)| matches!(s, Screen::Thread(_)))
            .count();
        assert_eq!(threads, 2, "the one sliding out is still held");
    });
    // Within the first few seconds: the schedule's own read comes at five, and is not it.
    let mut frames = 0;
    while !read(&mut rt, |st| {
        shown(st).is_some_and(|t| matches!(t.read, Read::Ready(_)))
    }) {
        frames += 1;
        assert!(frames < 200, "the screen opened last never read");
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn an_open_thread_reads_every_five_seconds() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    let reads = |fake: &Fake| {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/topics/10"))
            .count()
    };
    let before = reads(&fake);
    rt.frame(2.0);
    rt.frame(2.0);
    assert_eq!(reads(&fake), before, "not before five seconds");
    rt.frame(1.5);
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert_eq!(reads(&fake), before + 1);
}

#[test]
fn a_covered_thread_makes_no_requests() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    rt.update(|st, _| crate::ui::push(st, Screen::Stub(crate::ui::stub::Stub::new("Over"))));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let reads = |fake: &Fake| {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/topics/10"))
            .count()
    };
    // A read is counted in `seq` the moment it is asked for, so no wait is needed.
    let seq = |rt: &mut Runtime<State>| {
        let mut n = 0;
        rt.update(|st, _| {
            n = st
                .screens
                .iter()
                .map(|(_, s)| s)
                .filter_map(|s| {
                    if let Screen::Thread(t) = s {
                        Some(t.seq)
                    } else {
                        None
                    }
                })
                .sum::<u64>()
        });
        n
    };
    let (before, asked) = (seq(&mut rt), reads(&fake));
    for _ in 0..4 {
        rt.frame(2.0);
    }
    assert_eq!(seq(&mut rt), before, "a covered thread asked for a read");
    assert_eq!(reads(&fake), asked, "a covered thread reads again");
    // Back on top: one read at once, then the five-second schedule again.
    rt.update(|st, _| {
        crate::ui::back(st);
    });
    rt.frame(0.1);
    assert_eq!(seq(&mut rt), before + 1, "no read at once on return");
    until(&mut rt, |st| shown(st).is_some_and(|t| t.idle()));
    assert_eq!(reads(&fake), asked + 1);
    rt.frame(4.0);
    assert_eq!(seq(&mut rt), before + 1, "polled before five seconds");
    rt.frame(1.5);
    assert_eq!(seq(&mut rt), before + 2, "no periodic read after return");
}

#[test]
fn a_thread_covered_with_a_read_out_reads_again_when_it_lands_on_top() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, PHONE, 10);
    rt.update(|st, _| {
        crate::ui::push(st, Screen::Stub(crate::ui::stub::Stub::new("Over")));
        if let Some(Screen::Thread(t)) = st
            .screens
            .iter_mut()
            .map(|(_, s)| s)
            .find(|s| matches!(s, Screen::Thread(_)))
        {
            t.reading = true;
        }
    });
    rt.frame(0.1);
    rt.update(|st, _| {
        crate::ui::back(st);
    });
    let mut seq = 0;
    rt.update(|st, _| {
        if let Screen::Thread(t) = st.top() {
            seq = t.seq;
        }
    });
    rt.frame(0.1);
    rt.update(|st, _| {
        if let Screen::Thread(t) = st.top_mut() {
            assert_eq!(t.seq, seq, "read while one was out");
            t.reading = false;
        }
    });
    rt.frame(0.1);
    rt.update(|st, _| {
        if let Screen::Thread(t) = st.top() {
            assert_eq!(t.seq, seq + 1, "no catch-up read after it landed");
        }
    });
}

#[test]
fn the_view_follows_new_posts_and_reading_back_keeps_the_place() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/topics/500", long(40));
    let mut rt = opened(&fake, PHONE, 500);
    assert!(at_bottom(&rt));
    // A new post while at the bottom: the view goes with it.
    fake.serve("/api/topics/500", long(41));
    rt.update(|st, _| refresh(st, 500));
    until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "post-41") && at_bottom(&rt));
    // Reading back: a new post leaves the place and offers "New messages".
    wheel_up(&mut rt, 600.0);
    assert!(!at_bottom(&rt));
    let before = rect(&rt, "post-20");
    fake.serve("/api/topics/500", long(42));
    rt.update(|st, _| refresh(st, 500));
    until(&mut rt, |st| shown(st).is_some_and(|t| !t.reading));
    rt.frame(1.0 / 60.0);
    assert_eq!(rect(&rt, "post-20")[1], before[1]);
    assert!(has(&rt, "new-messages"));
    crate::ui_tests::tap(&mut rt, "new-messages");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(at_bottom(&rt) && !has(&rt, "new-messages"));
}
