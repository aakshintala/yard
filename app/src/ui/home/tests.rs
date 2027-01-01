use std::sync::Arc;

use rune::Runtime;
use rune::prefs::Prefs;

use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::ui_tests::{KEPT, MAC, PHONE, has, home_settled, kept, read, runtime, until};

#[test]
fn home_polling_does_not_interrupt_an_address_check() {
    use crate::ui_tests::{field_settled, tap, type_address};

    for event in 0..3 {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| find(st).unwrap().read = Read::Failed);
        rt.frame(1.0 / 60.0);
        tap(&mut rt, "change-address");
        rt.update(move |st, _| match event {
            0 => {
                tick(st);
            }
            1 => foreground(st),
            _ => {
                tick_nav(st);
            }
        });
        tap(&mut rt, "back");
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        assert!(
            has(&rt, "change-address"),
            "failed Home stays visible after Back"
        );
        tap(&mut rt, "change-address");
        type_address(&mut rt, "other.example.ts.net");
        fake.hold_reads("/api/nav");
        tap(&mut rt, "connect");
        assert!(crate::ui_tests::texts(&rt).contains(&"Connecting".to_owned()));
        rt.update(move |st, _| match event {
            0 => {
                tick(st);
            }
            1 => foreground(st),
            _ => {
                tick_nav(st);
            }
        });
        fake.release_reads();
        until(&mut rt, field_settled);
        assert_eq!(
            read(&mut rt, State::kept).as_deref(),
            Some("https://other.example.ts.net")
        );
        assert!(has(&rt, "home"));
    }
}

#[test]
fn direct_row_shows_unread_count_when_nothing_needs_the_owner() {
    let mut rt = opened(kept(KEPT), MAC);
    rt.update(|st, _| {
        let Some(Home {
            read: Read::Ready(l),
            ..
        }) = find(st)
        else {
            panic!("read")
        };
        for role in &mut l.nav.direct {
            role.unread = 0;
            role.needs_you = 0;
        }
        let role = l.nav.direct.first_mut().expect("a Direct role");
        role.unread = 27;
    });
    rt.frame(1.0 / 60.0);
    let texts = crate::ui_tests::texts(&rt);
    assert!(
        texts.iter().any(|text| text == "27"),
        "unread count missing: {texts:?}"
    );
}

/// Sets every Direct role's unread and needs-you counts, then the first role's to `unread` and
/// `needs_you`, and draws the frame.
/// Returns the role's name, whose row is `role-<name>`.
fn direct_counts(rt: &mut Runtime<State>, unread: u32, needs_you: u32) -> String {
    let mut role_name = String::new();
    rt.update(|st, _| {
        let Some(Home {
            read: Read::Ready(l),
            ..
        }) = find(st)
        else {
            panic!("read")
        };
        for role in &mut l.nav.direct {
            role.unread = 0;
            role.needs_you = 0;
        }
        let role = l.nav.direct.first_mut().expect("a Direct role");
        role.unread = unread;
        role.needs_you = needs_you;
        role_name = role.role.clone();
    });
    rt.frame(1.0 / 60.0);
    role_name
}

fn direct_label(rt: &Runtime<State>, role: &str) -> String {
    row_label(rt, &format!("role-{role}"))
}

/// The accessible label of the row keyed `key`.
fn row_label(rt: &Runtime<State>, key: &str) -> String {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .and_then(|e| e.label)
        .unwrap_or_else(|| panic!("no label on {key}"))
}

#[test]
fn a_channel_row_draws_its_unread_count_and_says_it_to_voiceover() {
    let mut rt = opened(kept(KEPT), MAC);
    rt.update(|st, _| {
        let Some(Home {
            read: Read::Ready(l),
            ..
        }) = find(st)
        else {
            panic!("read")
        };
        l.nav.general.unread = 2;
        l.nav.general.needs_you = 0;
    });
    rt.frame(1.0 / 60.0);
    let texts = crate::ui_tests::texts(&rt);
    assert!(
        texts.iter().any(|text| text == "2"),
        "channel count missing: {texts:?}"
    );
    let label = row_label(&rt, "channel-general");
    assert!(
        label.ends_with(", 2 unread"),
        "VoiceOver says the count: {label}"
    );

    rt.update(|st, _| {
        let Some(Home {
            read: Read::Ready(l),
            ..
        }) = find(st)
        else {
            panic!("read")
        };
        l.nav.general.unread = 0;
    });
    rt.frame(1.0 / 60.0);
    let label = row_label(&rt, "channel-general");
    assert!(!label.contains("unread"), "no count once read: {label}");
}

#[test]
fn direct_row_with_unread_and_nothing_needing_the_owner_counts_the_unread() {
    let mut rt = opened(kept(KEPT), MAC);
    let role = direct_counts(&mut rt, 2, 0);
    let texts = crate::ui_tests::texts(&rt);
    assert!(texts.iter().any(|text| text == "2"), "{texts:?}");
    let label = direct_label(&rt, &role);
    assert!(
        label.ends_with(", 2 unread"),
        "VoiceOver says the count: {label}"
    );
}

#[test]
fn direct_row_that_needs_the_owner_with_nothing_unread_has_no_count() {
    let mut rt = opened(kept(KEPT), MAC);
    let role = direct_counts(&mut rt, 0, 41);
    let texts = crate::ui_tests::texts(&rt);
    assert!(
        !texts.iter().any(|text| text == "41"),
        "needs-you drawn on the row: {texts:?}"
    );
    let label = direct_label(&rt, &role);
    assert!(!label.contains("unread"), "no unread words: {label}");
}

#[test]
fn direct_row_count_goes_once_its_threads_are_read() {
    let mut rt = opened(kept(KEPT), MAC);
    let role = direct_counts(&mut rt, 27, 0);
    assert!(crate::ui_tests::texts(&rt).iter().any(|text| text == "27"));
    direct_counts(&mut rt, 0, 0);
    let texts = crate::ui_tests::texts(&rt);
    assert!(
        !texts.iter().any(|text| text == "27"),
        "count left after read: {texts:?}"
    );
    let label = direct_label(&rt, &role);
    assert!(!label.contains("unread"), "{label}");
}

#[test]
fn pull_while_down_shows_busy_and_does_not_start_a_second_read() {
    let fake = Arc::new(Fake::console());
    let mut rt = running(&fake);
    fake.fail_reads("/api/nav", Some(500));
    rt.update(|st, _| refresh(st));
    until(&mut rt, |st| health(st) == Some(Health::Down));
    fake.fail_reads("/api/nav", None);
    fake.hold_reads("/api/nav");
    let held = fake.blocked();
    rt.update(|st, _| refresh(st));
    until_held(&mut rt, &fake, held);
    let held = fake.blocked();
    rt.update(|st, _| {
        find(st).unwrap().pull.set(-64.0);
        assert!(pulled(st));
        assert!(pull_read(st));
        assert!(!pull_read(st));
    });
    until_held(&mut rt, &fake, held);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "pull-spinner"));
    fake.release_reads();
    until(&mut rt, |st| health(st).is_none() && !reading(st));
    assert!(!read(&mut rt, |st| st
        .screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Home(h) if h.busy))));
}

#[test]
fn pull_while_loading_blocked_before_first_frame_reproduces_spinner_race() {
    let fake = Arc::new(Fake::console());
    fake.fail_reads("/api/nav", Some(500));
    fake.hold_reads("/api/nav");
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| {
        assert!(matches!(find(st).unwrap().read, Read::Loading));
        assert!(pull_read(st));
    });
    let start = std::time::Instant::now();
    while fake.blocked() == 0 {
        assert!(start.elapsed() < std::time::Duration::from_secs(10));
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
        if fake.blocked() > 0 {
            break;
        }
    }
    let spinner = has(&rt, "pull-spinner");
    fake.release_reads();
    assert!(
        spinner,
        "the spinner is missing when the read blocks before the first frame"
    );
}

#[test]
fn pull_while_loading_starts_a_read_and_failure_ends_busy() {
    let fake = Arc::new(Fake::console());
    fake.fail_reads("/api/nav", Some(500));
    fake.hold_reads("/api/nav");
    let before = fake.asked().len();
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| {
        assert!(matches!(find(st).unwrap().read, Read::Loading));
        assert!(pull_read(st));
    });
    let start = std::time::Instant::now();
    while fake.blocked() == 0 && start.elapsed() < std::time::Duration::from_secs(10) {
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
        if fake.blocked() > 0 {
            break;
        }
    }
    assert!(
        fake.blocked() > 0,
        "the pulled read is held before its timer"
    );
    assert!(
        fake.asked().len() > before,
        "the pull starts a read immediately"
    );
    assert!(has(&rt, "pull-spinner"));
    fake.release_reads();
    until(&mut rt, |st| fails(st) > 0);
    assert!(!has(&rt, "pull-spinner"));
    assert!(!read(&mut rt, |st| st
        .screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Home(h) if h.busy))));
}

/// Home read with `prefs`, once its lists land and, from 900 points, a place is open.
fn opened(prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
    let mut rt = runtime(&Arc::new(Fake::console()), prefs, size);
    rt.update(|st, _| refresh(st));
    until(&mut rt, home_settled);
    if size.0 >= super::super::WIDE {
        until(&mut rt, |st| st.depth() > 1);
    }
    rt
}

fn place(rt: &mut Runtime<State>) -> String {
    read(rt, |st| match st.top() {
        Screen::Channel(c) => c.place.title(),
        Screen::System(_) => "System".into(),
        Screen::Stub(_) => "stub".into(),
        Screen::Tickets(_) => "tickets".into(),
        Screen::Home(_) => "Home".into(),
        _ => "other".into(),
    })
}

fn kept_place(rt: &mut Runtime<State>) -> Option<String> {
    read(rt, |st| st.prefs.get::<String>(PLACE))
}

#[test]
fn the_phone_lists_six_channels_in_nav_order_then_more_channels_and_fewer_channels() {
    let mut rt = opened(kept(KEPT), PHONE);
    rt.update(|st, _| {
        let Some(Home {
            read: Read::Ready(l),
            ..
        }) = find(st)
        else {
            panic!("read")
        };
        l.nav.works.clear();
        // w2 is unread and w7 is the newest: neither moves a channel out of the nav's order.
        for i in 0..8 {
            l.nav.works.push(crate::client::nav::Work {
                slug: format!("w{i}"),
                name: format!("W{i}"),
                scope: String::new(),
                answers: None,
                open: 0,
                needs_you: 0,
                unread: if i == 2 { 3 } else { 0 },
                last_at: Some(i as i64),
                hidden: false,
            });
        }
    });
    rt.frame(1.0 / 60.0);
    let rows = |rt: &Runtime<State>| {
        rt.elements()
            .into_iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.key)
            .filter(|k| k.starts_with("channel-"))
            .collect::<Vec<_>>()
    };
    let first = rows(&rt);
    assert_eq!(
        first,
        [
            "channel-general",
            "channel-w0",
            "channel-w1",
            "channel-w2",
            "channel-w3",
            "channel-w4"
        ]
    );
    assert!(crate::ui_tests::texts(&rt).contains(&"More channels".to_string()));
    rt.click("channels-more");
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt).len(), 9);
    assert!(crate::ui_tests::texts(&rt).contains(&"Fewer channels".to_string()));
    rt.click("channels-more");
    rt.frame(1.0 / 60.0);
    assert_eq!(rows(&rt), first, "Fewer channels cuts to the same six");
}

#[test]
fn the_phone_lists_channels_in_nav_order_whatever_their_needs_unread_and_latest_post() {
    let mut rt = opened(kept(KEPT), PHONE);
    rt.update(|st, _| {
        let Some(Home {
            read: Read::Ready(l),
            ..
        }) = find(st)
        else {
            panic!("read")
        };
        l.nav.general.unread = 0;
        l.nav.general.needs_you = 0;
        l.nav.general.last_at = Some(0);
        l.nav.works.clear();
        // (slug, needs_you, unread, last_at)
        for (slug, needs_you, unread, last) in [
            ("a", 0, 0, 1),
            ("b", 2, 0, 5),
            ("c", 0, 4, 3),
            ("d", 0, 0, 9),
            ("e", 0, 0, 8),
            ("f", 0, 0, 7),
            ("g", 0, 0, 6),
        ] {
            l.nav.works.push(crate::client::nav::Work {
                slug: slug.into(),
                name: slug.to_uppercase(),
                scope: String::new(),
                answers: None,
                open: 0,
                needs_you,
                unread,
                last_at: Some(last),
                hidden: false,
            });
        }
    });
    rt.frame(1.0 / 60.0);
    let rows: Vec<String> = rt
        .elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.key)
        .filter(|k| k.starts_with("channel-"))
        .collect();
    // b needs the owner and c is unread, yet both keep the nav's order. f and g wait behind More.
    assert_eq!(
        rows,
        [
            "channel-general",
            "channel-a",
            "channel-b",
            "channel-c",
            "channel-d",
            "channel-e",
        ]
    );
}

#[test]
fn the_mac_opens_general_on_first_run_and_the_phone_opens_home() {
    let mut rt = opened(kept(KEPT), MAC);
    assert_eq!(place(&mut rt), "General");
    assert!(has(&rt, "main") && !has(&rt, "needs-list"), "not Needs you");
    let mut rt = opened(kept(KEPT), PHONE);
    assert_eq!(place(&mut rt), "Home");
}

#[test]
fn the_mac_opens_the_place_last_open_or_general_when_it_is_gone() {
    for (kept_as, shown) in [
        ("role:surveyor", "Surveyor"),
        ("work:eval", "Eval"),
        ("system", "System"),
        ("work:no-such-work", "General"),
        ("role:no-such-role", "General"),
    ] {
        let mut prefs = kept(KEPT);
        prefs.set(PLACE, kept_as).unwrap();
        let mut rt = opened(prefs, MAC);
        assert_eq!(place(&mut rt), shown, "{kept_as}");
    }
}

#[test]
fn a_place_opened_is_kept_and_so_are_the_stubs_and_tickets() {
    let mut rt = opened(kept(KEPT), MAC);
    assert_eq!(kept_place(&mut rt).as_deref(), Some("general"));
    crate::ui_tests::tap(&mut rt, "channel-eval");
    rt.frame(1.0 / 60.0);
    assert_eq!(kept_place(&mut rt).as_deref(), Some("work:eval"));
    rt.update(|_, tx| tx.scroll_into_view_in("home-list", "home-system"));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, "home-system");
    rt.frame(1.0 / 60.0);
    assert_eq!(kept_place(&mut rt).as_deref(), Some("system"));
    let (key, name) = ("home-tickets", "Tickets");
    rt.update(move |_, tx| tx.scroll_into_view_in("home-list", key));
    rt.frame(1.0 / 60.0);
    crate::ui_tests::tap(&mut rt, key);
    rt.frame(1.0 / 60.0);
    assert_eq!(place(&mut rt), name.to_lowercase());
    assert_eq!(
        kept_place(&mut rt).as_deref(),
        Some(name.to_lowercase().as_str())
    );
    assert!(!crate::ui_tests::has(&rt, "home-reports"));
}

#[test]
fn the_mac_opens_tickets_when_that_was_the_last_place() {
    let mut prefs = kept(KEPT);
    prefs.set(PLACE, "tickets").unwrap();
    let mut rt = opened(prefs, MAC);
    assert_eq!(place(&mut rt), "tickets");
}

#[test]
fn the_mac_relaunches_recent_and_keeps_its_place() {
    let mut prefs = kept(KEPT);
    prefs.set(PLACE, "recent").unwrap();
    let mut rt = opened(prefs, MAC);
    until(&mut rt, |st| {
        matches!(super::super::layout::main_screen(st), Screen::Recent(_))
    });
    assert_eq!(kept_place(&mut rt).as_deref(), Some("recent"));
}

#[test]
fn a_reports_place_kept_before_opens_system_on_its_reports_tab() {
    let mut prefs = kept(KEPT);
    prefs.set(PLACE, "reports").unwrap();
    let mut rt = opened(prefs, MAC);
    assert_eq!(place(&mut rt), "System");
    until(&mut rt, crate::ui::reports::settled);
    rt.frame(1.0 / 60.0);
    assert!(crate::ui_tests::has(&rt, "reports-list"));
    assert!(crate::ui_tests::has(&rt, "week-sentences"));
    assert_eq!(kept_place(&mut rt).as_deref(), Some("system"));
}

#[test]
fn settings_opened_before_the_lists_land_leaves_the_kept_place_for_back() {
    let mut prefs = kept(KEPT);
    prefs.set(PLACE, "system").unwrap();
    let fake = Arc::new(Fake::console());
    // The nav waits until Settings is open: a read that landed before the tap would open
    // the kept place first, and Settings would replace it (t-1172).
    fake.hold_reads("/api/nav");
    let mut rt = runtime(&fake, prefs, MAC);
    rt.update(|st, _| refresh(st));
    crate::ui_tests::tap(&mut rt, "side-settings");
    assert!(
        read(&mut rt, |st| matches!(st.top(), Screen::Settings(_))),
        "Settings is open before the lists land"
    );
    fake.release_reads();
    until(&mut rt, home_settled);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(place(&mut rt), "other", "Settings is still open");
    rt.update(|st, _| super::super::back(st));
    until(&mut rt, |st| st.depth() > 1);
    assert_eq!(place(&mut rt), "System");
}

#[test]
fn the_nav_draws_while_needs_you_and_the_inbox_are_still_held_back() {
    let fake = Arc::new(Fake::console());
    // The two optional reads hang: the nav alone must land and settle Home (t-1189, F-5460).
    fake.hold_reads("/api/needs-you");
    fake.hold_reads_also("/api/inbox");
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| refresh(st));
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Home(h) if matches!(h.read, Read::Ready(_))),
    );
    assert!(
        read(&mut rt, |st| matches!(
            st.top(),
            Screen::Home(h) if matches!(h.read, Read::Ready(_))
        )),
        "the nav's lists are drawn without the other two reads"
    );
    assert!(has(&rt, "home-health"));
    assert!(read(&mut rt, |st| !home_settled(st)));
    fake.release_reads();
    until(&mut rt, home_settled);
}

#[test]
fn pull_remains_busy_until_held_parts_land() {
    for inbox in [false, true] {
        for path in ["/api/needs-you", "/api/inbox"] {
            let fake = Arc::new(Fake::console());
            let mut rt = runtime(&fake, kept(KEPT), PHONE);
            rt.update(|st, _| refresh(st));
            until(&mut rt, home_settled);
            fake.hold_reads(path);
            rt.update(|st, _| assert!(begin_pull(st, inbox)));
            until(&mut rt, |st| {
                matches!(st.top(), Screen::Home(h)
                if h.reading.is_none() && (h.needs_pending || h.unread_pending))
            });
            assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(h)
                if if inbox { h.inbox_busy } else { h.busy })));
            rt.update(|st, _| assert!(!begin_pull(st, inbox)));
            fake.release_reads();
            until(&mut rt, home_settled);
            assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(h)
                if !h.busy && !h.inbox_busy)));
        }
    }
}

#[test]
fn pending_parts_are_not_superseded_by_the_scheduled_tick() {
    for path in ["/api/needs-you", "/api/inbox"] {
        let fake = Arc::new(Fake::console());
        fake.hold_reads(path);
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| {
            matches!(st.top(), Screen::Home(h)
            if matches!(h.read, Read::Ready(_)) && h.reading.is_none()
                && (h.needs_pending || h.unread_pending))
        });
        until_held(&mut rt, &fake, 0);
        let attempt = read(&mut rt, |st| st.attempt);
        rt.frame(EVERY + 0.5);
        let after = read(&mut rt, |st| st.attempt);
        fake.release_reads();
        assert_eq!(after, attempt, "{path} must finish before the next pass");
        until(&mut rt, home_settled);
    }
}

#[test]
fn recent_shows_loading_while_a_read_is_pending() {
    for (path, filter) in [
        ("/api/needs-you", "recent-filter-needs"),
        ("/api/inbox", "recent-filter-unread"),
    ] {
        let fake = Arc::new(Fake::console());
        fake.hold_reads(path);
        let mut rt = runtime(&fake, kept(KEPT), MAC);
        rt.update(|st, _| {
            find(st).unwrap().opened = true;
            refresh(st);
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Home(h) if matches!(h.read, Read::Ready(_))),
        );
        rt.update(|st, _| crate::ui::recent::open(st));
        rt.frame(1.0 / 60.0);
        crate::ui_tests::click(&mut rt, filter);
        let words = crate::ui_tests::texts(&rt);
        assert!(words.iter().any(|s| s == "Loading"), "{path}: {words:?}");
        assert!(
            !words
                .iter()
                .any(|s| s.contains("could not be read") || s.contains("Could not read")),
            "{path}: {words:?}"
        );
        fake.release_reads();
    }
}

#[test]
fn a_kept_inbox_place_opens_recent_on_all_without_the_needs_read() {
    let fake = Arc::new(Fake::console());
    fake.hold_reads("/api/needs-you");
    let mut prefs = kept(KEPT);
    prefs.set(PLACE, "inbox").unwrap();
    let mut rt = runtime(&fake, prefs, MAC);
    rt.update(|st, _| refresh(st));
    until(&mut rt, |st| matches!(st.top(), Screen::Recent(_)));
    assert!(read(&mut rt, |st| matches!(
        st.top(),
        Screen::Recent(r) if r.filter == crate::ui::recent::Filter::All
    )));
    assert_eq!(kept_place(&mut rt).as_deref(), Some("recent"));
    fake.release_reads();
}

#[test]
fn no_health_dot_is_drawn_before_a_read_has_answered() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.frame(0.0);
    assert!(!has(&rt, "home-health"), "yard is not known to run yet");
    rt.update(|st, _| refresh(st));
    until(&mut rt, home_settled);
    assert!(has(&rt, "home-health"));
}

#[test]
fn the_phone_title_scrolls_away_and_a_yard_pill_takes_its_place() {
    let mut rt = opened(kept(KEPT), (PHONE.0, 480.0));
    assert!(!has(&rt, "home-pill"));
    let [_, title_y, _, _] = crate::ui_tests::rect(&rt, "home-title");
    let list = crate::ui_tests::rect(&rt, "home-list");
    rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, -4000.0);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let [_, moved_y, _, moved_h] = crate::ui_tests::rect(&rt, "home-title");
    assert!(
        moved_y + moved_h < list[1],
        "title {title_y} then {moved_y}: still in view"
    );
    assert!(
        has(&rt, "home-pill"),
        "the pill shows once the title is under the top"
    );
    rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, 4000.0);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    assert!(!has(&rt, "home-pill"));
}

#[test]
fn the_system_row_draws_the_paused_mark_the_header_draws() {
    let fake = Arc::new(Fake::console());
    let mut nav: serde_json::Value =
        serde_json::from_str(crate::fixtures::nav::serve("/api/nav").unwrap()).unwrap();
    nav["system"]["state"] = "paused".into();
    fake.serve("/api/nav", nav.to_string());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| refresh(st));
    until(&mut rt, home_settled);
    let bars = crate::ui_tests::on_screen(&rt)
        .iter()
        .filter(|e| e.role == "img" && e.accessible_name.as_deref() == Some("Paused"))
        .count();
    assert_eq!(bars, 2, "the header's mark and the System row's");
}

#[test]
fn the_phone_list_ends_clear_of_the_bar_and_the_new_thread_button() {
    let mut rt = opened(kept(KEPT), PHONE);
    let list = crate::ui_tests::rect(&rt, "home-list");
    rt.wheel(list[0] + list[2] / 2.0, list[1] + list[3] / 2.0, -4000.0);
    for _ in 0..40 {
        rt.frame(1.0 / 60.0);
    }
    let [_, bar_y, _, _] = crate::ui_tests::rect(&rt, "home-bar");
    let [_, new_y, _, _] = crate::ui_tests::rect(&rt, "home-new");
    let [_, last_y, _, last_h] = crate::ui_tests::rect(&rt, "home-tickets");
    let end = last_y + last_h;
    assert!(
        end <= new_y && end <= bar_y,
        "last row ends at {end}, + at {new_y}, bar at {bar_y}"
    );
}

/// How many times the fake was asked for the nav.
fn navs(fake: &Fake) -> usize {
    fake.asked()
        .iter()
        .filter(|u| u.ends_with("/api/nav"))
        .count()
}

/// Frames of 1/60 s until the fake has been asked for the nav more than `before` times: the
/// read has started and, if held, is held. Fails after 10 s.
#[track_caller]
fn until_asked(rt: &mut Runtime<State>, fake: &Fake, before: usize) {
    let start = std::time::Instant::now();
    while navs(fake) <= before {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "no nav read in 10 s"
        );
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Frames of 1/60 s until more than `before` reads are held in the fake, past being recorded:
/// a read is asked before it is held, so being asked is not enough. Fails after 10 s.
#[track_caller]
fn until_held(rt: &mut Runtime<State>, fake: &Fake, before: usize) {
    let start = std::time::Instant::now();
    while fake.blocked() <= before {
        assert!(
            start.elapsed() < std::time::Duration::from_secs(10),
            "no read held in 10 s"
        );
        rt.frame(1.0 / 60.0);
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// t-1258: Down stays while one read has not landed. Home starts no other read while the last
/// one is out, and gives that read no deadline, so a read whose answer never lands (a task
/// that died, an answer the UI thread never took) keeps Down on screen until a relaunch.
#[test]
fn a_read_that_never_lands_is_given_up_and_read_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| refresh(st));
    until(&mut rt, home_settled);
    fake.fail_reads("/api/nav", Some(500));
    rt.update(|st, _| refresh(st));
    until(&mut rt, |st| health(st) == Some(Health::Down));
    // yardd is back, but the next read's answer is held: it never lands.
    fake.fail_reads("/api/nav", None);
    fake.hold_reads("/api/nav");
    let held = fake.blocked();
    rt.update(|st, _| refresh(st));
    until_held(&mut rt, &fake, held);
    let out = navs(&fake);
    // Past one retry interval and still within the limit, the read is waited on.
    rt.frame(EVERY + 0.01);
    assert_eq!(navs(&fake), out, "the read out was not waited on");
    // Past the limit it is given up and read again, though the answer never came.
    rt.frame(OUT_LIMIT);
    until_held(&mut rt, &fake, held + 1);
    assert!(navs(&fake) > out);
    fake.release_reads();
}

/// Home on the phone, its lists landed and running.
fn running(fake: &Arc<Fake>) -> Runtime<State> {
    let mut rt = runtime(fake, kept(KEPT), PHONE);
    rt.update(|st, _| refresh(st));
    until(&mut rt, home_settled);
    assert_eq!(read(&mut rt, health), None);
    rt
}

#[test]
fn five_sign_in_answers_do_not_show_down() {
    let fake = Arc::new(Fake::console());
    fake.require_session("reader-token");
    fake.require_reader();
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| crate::ui::signin::forward(st));
    for _ in 0..5 {
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| !reading(st));
    }
    assert_ne!(read(&mut rt, health), Some(Health::Down));
    assert!(
        read(&mut rt, |st| st.signin.open),
        "the sign-in sheet is not open"
    );
}

/// A 401 `sign_in` between failed reads is an answer: it clears the failed count, so Down shows
/// only after three failed reads in a row again, and the retry after it waits as a failed read's
/// does (4 s after the third read in a row that did not land).
#[test]
fn a_sign_in_answer_between_failed_reads_is_not_down() {
    let fake = Arc::new(Fake::console());
    fake.require_session("reader-token");
    fake.require_reader();
    fake.set_token(KEPT, Some("reader-token".into()));
    let mut rt = running(&fake);
    fake.fail_reads("/api/nav", Some(500));
    rt.update(|st, _| refresh(st));
    until_never_down(&mut rt, |st| fails(st) == 1 && !reading(st));
    rt.update(|st, _| st.due = Some(st.clock));
    until_never_down(&mut rt, |st| fails(st) == 2 && !reading(st));
    fake.require_session("expired");
    rt.update(|st, _| st.due = Some(st.clock));
    until_never_down(&mut rt, |st| fails(st) == 0 && !reading(st));
    let wait = read(&mut rt, |st| st.due.unwrap() - st.clock);
    assert!(
        (3.0..=4.0).contains(&wait),
        "the retry after sign-in waits {wait} s"
    );
    fake.require_session("reader-token");
    rt.update(|st, _| st.due = Some(st.clock));
    until_never_down(&mut rt, |st| fails(st) == 1 && !reading(st));
    rt.update(|st, _| st.due = Some(st.clock));
    until_never_down(&mut rt, |st| fails(st) == 2 && !reading(st));
    rt.update(|st, _| st.due = Some(st.clock));
    until(&mut rt, |st| health(st) == Some(Health::Down));
    assert_eq!(read(&mut rt, fails), TRIES);
}

/// With no list ever read, three failed reads draw "Could not reach Yard". A 401 `sign_in` after
/// them is an answer: Down clears and so does that view, which goes back to Loading.
#[test]
fn a_sign_in_answer_clears_the_failed_view_when_no_list_has_landed() {
    let fake = Arc::new(Fake::console());
    fake.require_session("reader-token");
    fake.require_reader();
    fake.set_token(KEPT, Some("reader-token".into()));
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    fake.fail_reads("/api/nav", Some(500));
    rt.update(|st, _| refresh(st));
    until(&mut rt, |st| health(st) == Some(Health::Down));
    assert!(
        has(&rt, "home-error"),
        "the failed view is not drawn at Down"
    );
    fake.fail_reads("/api/nav", None);
    fake.require_session("expired");
    // A pull keeps the failed view while its read is out, which is where the view can outlive
    // Down; a scheduled refresh would have set Loading first.
    rt.update(|st, _| assert!(pull_read(st)));
    until(&mut rt, |st| !reading(st));
    assert_eq!(read(&mut rt, health), None);
    assert!(
        !has(&rt, "home-error"),
        "Could not reach Yard after Yard answered sign-in"
    );
}

/// Home's failed reads in a row.
fn fails(st: &State) -> u32 {
    st.screens
        .iter()
        .find_map(|(_, s)| match s {
            Screen::Home(h) => Some(h.fails),
            _ => None,
        })
        .unwrap_or_default()
}

/// Frames of 1/60 s until `done`, failing if Home shows Down on the way.
fn until_never_down(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    until(rt, |st| {
        assert_ne!(
            health(st),
            Some(Health::Down),
            "one failed read showed Down"
        );
        done(st)
    });
}

/// t-1258, a single failed read: it is retried within a second, and Down does not show.
#[test]
fn one_failed_read_is_retried_at_once_without_down() {
    let fake = Arc::new(Fake::console());
    let mut rt = running(&fake);
    fake.fail_reads("/api/nav", Some(500));
    rt.update(|st, _| refresh(st));
    until_never_down(&mut rt, |st| fails(st) == 1);
    fake.fail_reads("/api/nav", None);
    let wait = read(&mut rt, |st| st.due.unwrap() - st.clock);
    assert!(wait <= 1.0, "the retry waits {wait} s");
    until_never_down(&mut rt, |st| fails(st) == 0 && !reading(st));
    assert_eq!(read(&mut rt, health), None);
}

/// t-1258, failed reads and timeouts: Down shows only after the retries fail, the retries back
/// off to a cap of 30 s or less, and the first read that lands clears Down.
#[test]
fn reads_that_keep_failing_show_down_then_clear_within_one_retry() {
    for status in [500, 0] {
        let fake = Arc::new(Fake::console());
        let mut rt = running(&fake);
        fake.fail_reads("/api/nav", Some(status));
        rt.update(|st, _| refresh(st));
        until_never_down(&mut rt, |st| fails(st) == TRIES - 1);
        until(&mut rt, |st| health(st) == Some(Health::Down));
        assert_eq!(
            read(&mut rt, fails),
            TRIES,
            "status {status}: Down before the retries ran out"
        );
        // The retries back off, and never wait longer than 30 s.
        let waits: Vec<f64> = (1..=10).map(backoff).collect();
        assert!(waits.windows(2).all(|w| w[0] <= w[1]), "{waits:?}");
        assert!(waits.iter().all(|w| *w <= 30.0), "{waits:?}");
        // yardd answers again: the next retry, at most one interval away, clears Down.
        fake.fail_reads("/api/nav", None);
        let wait = read(&mut rt, |st| st.due.unwrap() - st.clock);
        assert!(
            wait <= backoff(TRIES),
            "status {status}: the retry waits {wait} s"
        );
        rt.frame(wait + 0.01);
        until(&mut rt, |st| health(st).is_none());
    }
}

/// t-1258, a yardd restart that drops the read that is out: its answer never lands, so after
/// [`OUT_LIMIT`] it is given up and read again, and that read clears Down.
#[test]
fn a_read_dropped_by_a_restart_is_given_up_and_the_next_clears_down() {
    let fake = Arc::new(Fake::console());
    let mut rt = running(&fake);
    fake.fail_reads("/api/nav", Some(0));
    rt.update(|st, _| refresh(st));
    until(&mut rt, |st| health(st) == Some(Health::Down));
    // The restart: the next read is taken and never answered.
    fake.fail_reads("/api/nav", None);
    fake.hold_reads("/api/nav");
    let held = fake.blocked();
    rt.update(|st, _| refresh(st));
    until_held(&mut rt, &fake, held);
    // yardd is back, and the lost read stays lost: no later read is held.
    fake.hold_reads("/nowhere");
    let out = navs(&fake);
    rt.frame(EVERY + 0.01);
    assert_eq!(
        read(&mut rt, health),
        Some(Health::Down),
        "within its limit, it is waited on"
    );
    assert_eq!(navs(&fake), out);
    rt.frame(OUT_LIMIT);
    until(&mut rt, |st| health(st).is_none());
    assert!(navs(&fake) > out, "no read after the lost one");
    fake.release_reads();
}

/// t-1258, a read that stalls through its deadline and then times out, three times: each is a
/// failed read, Down shows on the third and not before, and the first read that lands
/// afterwards clears it.
#[test]
fn reads_that_time_out_show_down_after_the_retries_and_recover() {
    let stall = std::time::Duration::from_millis(150);
    let fake = Arc::new(Fake::console());
    let mut rt = running(&fake);
    // Every nav read waits out the stall, then has no answer, as one the client gives up on.
    fake.time_out_reads("/api/nav", Some(stall));
    let start = std::time::Instant::now();
    rt.update(|st, _| refresh(st));
    assert!(read(&mut rt, reading));
    for tried in 1..TRIES {
        until_never_down(&mut rt, |st| fails(st) == tried);
    }
    until(&mut rt, |st| health(st) == Some(Health::Down));
    assert_eq!(
        read(&mut rt, fails),
        TRIES,
        "Down before the retries ran out"
    );
    assert!(
        start.elapsed() >= stall * TRIES,
        "the reads did not wait out their stall"
    );
    // yardd answers again: the next retry clears Down within its interval.
    fake.time_out_reads("/api/nav", None);
    let wait = read(&mut rt, |st| st.due.unwrap() - st.clock);
    assert!(wait <= backoff(TRIES), "the retry waits {wait} s");
    until(&mut rt, |st| health(st).is_none());
    assert_eq!(read(&mut rt, fails), 0);
}

/// Whether Home still shows Loading.
fn loading(st: &State) -> bool {
    st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Home(h) if matches!(h.read, Read::Loading)))
}

/// t-1258, a launch with the console unreachable: the first failed read is retried, not shown
/// as Down; Down shows after the retries fail, and the first read that lands clears it.
#[test]
fn a_first_read_that_fails_is_retried_before_down_shows() {
    let fake = Arc::new(Fake::console());
    fake.fail_reads("/api/nav", Some(500));
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| refresh(st));
    until_never_down(&mut rt, |st| fails(st) == 1);
    assert!(read(&mut rt, loading), "the first failure shows an error");
    until_never_down(&mut rt, |st| fails(st) == TRIES - 1);
    until(&mut rt, |st| health(st) == Some(Health::Down));
    assert_eq!(read(&mut rt, fails), TRIES);
    fake.fail_reads("/api/nav", None);
    until(&mut rt, |st| health(st).is_none() && home_settled(st));
    assert_eq!(read(&mut rt, fails), 0);
}

/// t-1258, back to the foreground after a network change: a Home that is down reads at once,
/// giving up the read that is out, with no frame time passing.
#[test]
fn coming_back_to_the_foreground_reads_at_once_and_clears_down() {
    let fake = Arc::new(Fake::console());
    let mut rt = running(&fake);
    fake.fail_reads("/api/nav", Some(0));
    rt.update(|st, _| refresh(st));
    until(&mut rt, |st| health(st) == Some(Health::Down));
    // The next read hangs on a connection from before the network change.
    fake.fail_reads("/api/nav", None);
    fake.hold_reads("/api/nav");
    let held = fake.blocked();
    rt.update(|st, _| refresh(st));
    until_held(&mut rt, &fake, held);
    fake.hold_reads("/nowhere");
    let due = read(&mut rt, |st| st.due.unwrap());
    rt.update(|st, tx| super::super::shown(st, true, tx));
    until(&mut rt, |st| health(st).is_none());
    // Landed on frames of 1/60 s, well before the schedule or the lost read's limit.
    assert!(
        read(&mut rt, |st| st.clock) < due,
        "the read waited for the schedule"
    );
    fake.release_reads();
}

/// t-1258, back to the foreground with Home running and no read out: it still reads at once,
/// not at the next tick.
#[test]
fn coming_back_to_the_foreground_reads_at_once_when_running() {
    let fake = Arc::new(Fake::console());
    let mut rt = running(&fake);
    assert!(!read(&mut rt, reading));
    let due = read(&mut rt, |st| st.due.unwrap());
    let before = navs(&fake);
    rt.update(|st, tx| super::super::shown(st, true, tx));
    assert!(
        read(&mut rt, reading),
        "no read started with the hook, before any frame"
    );
    until_asked(&mut rt, &fake, before);
    until(&mut rt, |st| !reading(st));
    // On frames of 1/60 s: the schedule, `due`, was ten seconds away.
    assert!(
        read(&mut rt, |st| st.clock) < due,
        "the read waited for the schedule"
    );
}

/// t-1258, the window closed: no frame runs, so the clock stands still, and a nav read that
/// never lands is given up by the closed ticks, [`EVERY`] apart, and read again.
#[test]
fn a_closed_windows_lost_nav_read_is_given_up_without_a_frame() {
    let fake = Arc::new(Fake::console());
    let mut rt = running(&fake);
    fake.hold_reads("/api/nav");
    let held = fake.blocked();
    assert!(read_started(&mut rt));
    until_held(&mut rt, &fake, held);
    let out = navs(&fake);
    let ticks = (OUT_LIMIT / EVERY).ceil() as u32;
    for tick in 1..ticks {
        assert!(
            !read_started(&mut rt),
            "tick {tick} gave up a read at {} s",
            f64::from(tick) * EVERY
        );
    }
    assert_eq!(navs(&fake), out);
    assert!(
        read_started(&mut rt),
        "tick {ticks}: the lost read was still waited on"
    );
    until_held(&mut rt, &fake, held + 1);
    fake.release_reads();
}

/// One closed-window tick of the nav read, with no frame: whether it started a read.
fn read_started(rt: &mut Runtime<State>) -> bool {
    let started = std::sync::atomic::AtomicBool::new(false);
    let started = Arc::new(started);
    let flag = Arc::clone(&started);
    rt.update(move |st, _| flag.store(tick_nav(st), std::sync::atomic::Ordering::Relaxed));
    started.load(std::sync::atomic::Ordering::Relaxed)
}
