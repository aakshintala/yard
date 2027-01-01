//! Ordinary use, driven through the app with no window, to the summary the console is sent.
//! Rune draws to no window here, so each frame's drawn callback is made by hand.

use super::*;
use crate::client::Method;
use crate::fixtures::Fake;
use crate::ui_tests::{DAY, KEPT, NOW, PHONE, device_for, read, runtime_with};
use rune::Runtime;
use rune::prefs::Prefs;
use std::path::Path;

fn draw(rt: &mut Runtime<State>) {
    rt.frame(1.0 / 60.0);
    drawn(&rt.state);
}

#[track_caller]
fn draw_until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    let start = Instant::now();
    while !done(&rt.state) {
        assert!(start.elapsed() < Duration::from_secs(10), "never drawn");
        std::thread::sleep(Duration::from_millis(2));
        draw(rt);
    }
}

/// The iPhone started on the settings at `path`, signed in, on the day `now` gives.
fn started(fake: &Arc<Fake>, path: &Path, now: fn() -> i64) -> Runtime<State> {
    let mut device = device_for(PHONE);
    device.now = now;
    let mut rt = runtime_with(fake, Prefs::at(path), device, PHONE);
    rt.update(|st, _| signin::given(st));
    rt
}

fn summaries(fake: &Fake) -> Vec<serde_json::Value> {
    fake.written()
        .iter()
        .filter(|(method, url, _)| {
            matches!(method, Method::Json) && *url == format!("{KEPT}/api/app-speed")
        })
        .map(|(_, _, body)| serde_json::from_slice(body).unwrap())
        .collect()
}

/// The app comes to the front and any attempt to send runs to its end, showing nothing.
fn to_the_front(rt: &mut Runtime<State>) {
    rt.update(|st, tx| crate::ui::poll::shown(st, true, tx));
    draw_until(rt, |st| !st.speed.as_ref().unwrap().borrow().sending);
    assert!(!rt.state.signin.open && rt.state.updating == 0 && rt.state.notice.is_none());
}

#[test]
fn a_day_of_use_is_sent_whole_once_it_is_over_and_taken() {
    let dir = std::env::temp_dir().join(format!("yard-daily-speed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("prefs.json");
    let mut prefs = Prefs::at(&path);
    prefs.set("origin", KEPT).unwrap();
    drop(prefs);

    let fake = Arc::new(Fake::console());
    let mut rt = started(&fake, &path, || NOW);
    rt.update(|st, _| {
        st.speed.as_mut().unwrap().get_mut().start = Some(SystemTime::now());
        home::refresh(st);
    });
    draw_until(&mut rt, ready);
    let role = home::nav_now(&rt.state).unwrap().direct[0].role.clone();
    let place = super::super::measure::by_length(home::nav_now(&rt.state).unwrap()).remove(0);
    rt.update(move |st, _| channel::open(st, place));
    draw(&mut rt);
    draw_until(&mut rt, ready);
    rt.update(|st, _| thread::open(st, KEPT.into(), 30, "Private title".into()));
    draw(&mut rt);
    draw_until(&mut rt, ready);
    draw(&mut rt);
    // Four frames that move the list are three intervals between them, one of them slow; the
    // fifth comes after a second's rest, so it starts another scroll.
    let clock = Instant::now();
    for at in [0, 10, 30, 40, 1040] {
        rt.wheel(195.0, 400.0, 40.0);
        rt.frame(1.0 / 60.0);
        let t = rt.state.speed.as_ref().unwrap();
        t.borrow_mut().drawn(
            &rt.state,
            SystemTime::now(),
            clock + Duration::from_millis(at),
        );
    }
    rt.update(|st, _| system::open(st));
    draw(&mut rt);
    draw_until(&mut rt, ready);
    rt.update(move |st, _| channel::open(st, channel::Place::Role(role)));
    draw(&mut rt);
    draw_until(&mut rt, ready);
    rt.update(|st, _| home::go_home(st));
    draw(&mut rt);
    // An opening the owner left the app during is no measure of the app.
    rt.update(|st, _| system::open(st));
    rt.update(|st, tx| crate::ui::poll::shown(st, false, tx));
    draw(&mut rt);
    to_the_front(&mut rt);
    assert_eq!(summaries(&fake).len(), 0, "a day under way is not sent");
    // One of the system's reports, given twice, and the app ended with nothing more saved.
    let report = Report {
        cpu_ms: Some(1500.0),
        ..Report::default()
    };
    rt.update(move |st, _| reported(st, &[report.clone(), report]));
    drop(rt);

    // The next day an update of the service is under way, and then the owner's own day is
    // still the one before.
    fake.answer_each("/api/app-speed", &[(409, r#"{"error":"deploying"}"#)]);
    let mut rt = started(&fake, &path, || NOW + DAY);
    to_the_front(&mut rt);
    to_the_front(&mut rt);
    assert_eq!(summaries(&fake).len(), 1, "one attempt an hour");
    drop(rt);
    fake.answer_each("/api/app-speed", &[(400, "{}"), (200, "{}")]);
    let mut rt = started(&fake, &path, || NOW + DAY);
    to_the_front(&mut rt);
    rt.state.device.now = || NOW + DAY + AGAIN;
    to_the_front(&mut rt);
    drop(rt);
    let mut rt = started(&fake, &path, || NOW + DAY + 2 * AGAIN);
    to_the_front(&mut rt);
    read(&mut rt, |st| {
        assert!(
            !st.speed
                .as_ref()
                .unwrap()
                .borrow()
                .days
                .waiting("2026-12-03")
        );
    });

    let sent = summaries(&fake);
    assert_eq!(sent.len(), 3, "a day taken is not sent again");
    assert!(sent.iter().all(|s| *s == sent[0]), "{sent:?}");
    let day = &sent[0];
    assert_eq!(
        (
            &day["day"],
            &day["device"],
            &day["app_version"],
            &day["system_version"]
        ),
        (
            &"2026-12-02".into(),
            &"iphone".into(),
            &"7.8.9".into(),
            &"15.0".into()
        )
    );
    let count = |name: &str| day["figures"][name]["value"].as_f64();
    for name in [
        "start", "content", "home", "channel", "thread", "direct", "system",
    ] {
        assert_eq!(
            count(&format!("app.{name}_ms.count")),
            Some(1.0),
            "{name}: {day}"
        );
    }
    assert_eq!(count("app.scroll.frames"), Some(3.0), "{day}");
    assert_eq!(count("app.scroll.over_16_7"), Some(1.0), "{day}");
    assert_eq!(count("app.cpu_ms.total"), Some(1500.0), "{day}");
    assert_eq!(day["figures"].as_object().unwrap().len(), 7 * 4 + 3);
    let _ = std::fs::remove_dir_all(dir);
}

/// A confirmed iOS frame records an opening, while polls without a confirmed drawing cannot
/// turn an idle gap into a false duration.
#[test]
fn ios_first_frame_and_confirmed_opening() {
    let fake = Arc::new(Fake::console());
    let mut prefs = Prefs::memory();
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime_with(&fake, prefs, device_for(PHONE), PHONE);
    rt.update(|st, _| signin::given(st));
    let limit = Instant::now();
    while !ready(&rt.state) {
        assert!(
            limit.elapsed() < Duration::from_secs(10),
            "home never ready"
        );
        std::thread::sleep(Duration::from_millis(2));
        rt.frame(1.0 / 60.0);
    }
    let frames = std::rc::Rc::new(RefCell::new(Frames::default()));
    let wall = SystemTime::now();
    let clock = Instant::now();
    rt.update(|st, _| {
        st.speed_frames = Some(frames.clone());
        let tracker = st.speed.as_mut().unwrap().get_mut();
        tracker.start = Some(wall - Duration::from_millis(500));
        tracker.drawn = false;
        capture(st);
        ios_ready(st, wall, clock);
    });
    let figures = |rt: &Runtime<State>| {
        serde_json::to_value(&rt.state.speed.as_ref().unwrap().borrow().days).unwrap()
    };
    let day = figures(&rt);
    assert_eq!(day["days"]["2026-12-02"]["timings"]["start_ms"][0], 500.0);

    // Confirmed scrolling samples use the live layout offset and discard a held-still gap.
    let pull = match rt.state.top() {
        Screen::Home(h) => h.pull.clone(),
        _ => panic!("home not shown"),
    };
    let origin = Instant::now();
    for (offset, ms) in [
        (0.0, 0),
        (10.0, 10),
        (20.0, 20),
        (30.0, 40),
        (40.0, 50),
        (50.0, 1050),
    ] {
        pull.set(offset);
        let time = origin + Duration::from_millis(ms);
        let mut frames = rt.state.speed_frames.as_ref().unwrap().borrow_mut();
        frames.begin(time);
        frames.confirmed(wall, time);
        drop(frames);
        rt.update(|st, _| frame(st));
    }
    let day = figures(&rt);
    assert_eq!(day["days"]["2026-12-02"]["frames"], 3);
    assert_eq!(day["days"]["2026-12-02"]["over"], 1);

    rt.update(|st, _| system::open(st));
    let limit = Instant::now();
    while !ready(&rt.state) {
        assert!(
            limit.elapsed() < Duration::from_secs(10),
            "system never ready"
        );
        std::thread::sleep(Duration::from_millis(2));
        rt.frame(1.0 / 60.0);
    }
    // A ready view and even a later poll do not count without a drawn-frame observation.
    rt.frame(1.0);
    let day = figures(&rt);
    assert!(day["days"]["2026-12-02"]["timings"]["system_ms"].is_null());
    {
        let mut frames = rt.state.speed_frames.as_ref().unwrap().borrow_mut();
        frames.begin(Instant::now());
        frames.confirmed(SystemTime::now(), Instant::now());
    }
    rt.update(|st, _| frame(st));
    let day = figures(&rt);
    assert_eq!(
        day["days"]["2026-12-02"]["timings"]["system_ms"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// Content which lands after the first frame is counted only after a later drawn frame.
#[test]
fn ios_content_after_first_frame() {
    let fake = Arc::new(Fake::console());
    let mut prefs = Prefs::memory();
    prefs.set("origin", KEPT).unwrap();
    let mut rt = runtime_with(&fake, prefs, device_for(PHONE), PHONE);
    let wall = SystemTime::now();
    let frames = std::rc::Rc::new(RefCell::new(Frames::default()));
    rt.update(|st, _| {
        assert!(!ready(st));
        st.speed_frames = Some(frames);
        let tracker = st.speed.as_mut().unwrap().get_mut();
        tracker.start = Some(wall - Duration::from_millis(500));
        tracker.drawn = false;
        capture(st);
        ios_ready(st, wall, Instant::now());
        signin::given(st);
    });
    let limit = Instant::now();
    while !ready(&rt.state) {
        assert!(
            limit.elapsed() < Duration::from_secs(10),
            "home never ready"
        );
        std::thread::sleep(Duration::from_millis(2));
        rt.frame(1.0 / 60.0);
    }
    let figures = |rt: &Runtime<State>| {
        serde_json::to_value(&rt.state.speed.as_ref().unwrap().borrow().days).unwrap()
    };
    assert!(figures(&rt)["days"]["2026-12-02"]["timings"]["content_ms"].is_null());
    {
        let mut frames = rt.state.speed_frames.as_ref().unwrap().borrow_mut();
        frames.begin(Instant::now());
        frames.confirmed(SystemTime::now(), Instant::now());
    }
    rt.update(|st, _| frame(st));
    assert_eq!(
        figures(&rt)["days"]["2026-12-02"]["timings"]["content_ms"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

/// A run that moves by itself would be sent as the owner's use.
#[test]
fn a_measuring_run_or_a_copy_is_not_ordinary_use() {
    let flags = |args: &[&str]| {
        crate::flags::Flags::parse(args.iter().map(std::ffi::OsString::from)).unwrap()
    };
    assert!(wanted(&flags(&[])));
    assert!(!wanted(&flags(&["--data-dir", "/tmp/x", "--measure-app"])));
    assert!(!wanted(&flags(&["--data-dir", "/tmp/x"])));
}
