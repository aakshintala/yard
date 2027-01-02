//! Address entry and first-launch flows, with their local fetch and preferences fakes.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

use rune::Key;
use rune::prefs::Prefs;

use crate::client::{Answer, Fetch, NoAnswer};
use crate::fixtures::Fake;
use crate::profile::Profile;
use crate::ui::{self, State};
use crate::ui_tests::*;

#[test]
fn first_launch_shows_the_field() {
    for (size, name) in [(PHONE, "field-phone"), (MAC, "field-mac")] {
        let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), size);
        assert!(has(&rt, "address") && has(&rt, "connect"));
        assert!(!has(&rt, "home"));
        assert!(!has(&rt, "back"), "first launch has nowhere to return");
        compare(&mut rt, name);
    }
}

#[test]
fn a_good_origin_is_kept_and_home_shows() {
    let fake = Arc::new(Fake::console());
    for (size, name) in [(PHONE, "home-phone"), (MAC, "home-mac")] {
        let mut rt = runtime(&fake, Prefs::memory(), size);
        type_address(&mut rt, " Yard.example.ts.net/threads/4?x#y ");
        tap(&mut rt, "connect");
        until(&mut rt, field_settled);
        assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
        assert!(has(&rt, "home"), "{:?}", texts(&rt));
        // Home reads Needs you and the inbox after the field's check; the tickets count is nav's.
        until(&mut rt, |st| st.landed == 2);
        assert!(has(&rt, "home-tickets") && !has(&rt, "unread-2"));
        // The tap on Connect left the mouse over General's first post, whose hover bar would
        // cover the day line above it, a text only its edges show and rasterisers draw alike by
        // no rule.
        rt.pointer_move(-1.0, -1.0);
        rt.frame(1.0 / 60.0);
        compare(&mut rt, name);
    }
    // The Mac then opens General beside the left column, and reads its threads.
    let lists = [
        "nav",
        "needs-you",
        "inbox",
        "owner-availability",
        "skills",
        "system",
        "topics?general=1&state=any&order=started",
    ]
    .map(|r| format!("{KEPT}/api/{r}"));
    assert!(
        fake.asked().iter().all(|url| lists.contains(url)),
        "{:?}",
        fake.asked()
    );
}

#[test]
fn http_is_refused_at_the_field() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, Prefs::memory(), PHONE);
    type_address(&mut rt, "http://yard.example.ts.net");
    tap(&mut rt, "connect");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"The address must start with https".to_owned()));
    assert!(fake.asked().is_empty(), "nothing is fetched");
    assert_eq!(read(&mut rt, State::kept), None);
    compare(&mut rt, "field-http-phone");
}

#[test]
fn no_answer_stays_on_the_field() {
    let mut rt = runtime(&Arc::new(Fake::silent()), Prefs::memory(), PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    tap(&mut rt, "connect");
    until(&mut rt, field_settled);
    assert!(texts(&rt).contains(&format!("Could not reach Yard at {KEPT}")));
    assert!(
        texts(&rt).contains(&"yard.example.ts.net".to_owned()),
        "what was typed stays"
    );
    assert_eq!(read(&mut rt, State::kept), None);
    compare(&mut rt, "field-no-answer-phone");
}

#[test]
fn an_answer_that_is_not_yard_stays_on_the_field() {
    for fake in [
        Fake::answering(200, "<html></html>"),
        Fake::answering(404, "{}"),
    ] {
        let mut rt = runtime(&Arc::new(fake), Prefs::memory(), PHONE);
        type_address(&mut rt, "yard.example.ts.net");
        tap(&mut rt, "connect");
        until(&mut rt, field_settled);
        assert!(texts(&rt).contains(&"That address did not answer as Yard".to_owned()));
        assert!(!has(&rt, "home"));
        assert_eq!(read(&mut rt, State::kept), None);
    }
}

#[test]
fn a_later_launch_goes_straight_to_home() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    assert!(has(&rt, "home") && has(&rt, "home-loading"));
    assert!(fake.asked().is_empty(), "no check before Home");
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    assert!(has(&rt, "channel-general"));
}

#[test]
fn home_that_cannot_read_offers_try_again_and_change_address() {
    let fake = Arc::new(Fake::silent());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    // Three failed nav reads and their backoffs need more wall time on a busy check host.
    until_within(&mut rt, Duration::from_secs(60), home_settled);
    assert!(texts(&rt).contains(&format!("Could not reach Yard at {KEPT}")));
    assert!(has(&rt, "try-again") && has(&rt, "change-address"));
    compare(&mut rt, "home-failed-phone");
    tap(&mut rt, "change-address");
    assert!(has(&rt, "back"), "the failed Home can be returned to");
    type_address(&mut rt, "other.example.ts.net");
    tap(&mut rt, "back");
    assert!(has(&rt, "change-address"), "back returns to failed Home");
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));

    // Hold the button's nav answer until after the tap, so a timed retry cannot make the failed
    // view disappear before it and Loading proves the press started a read.
    until(&mut rt, home_settled);
    fake.hold_reads("/api/nav");
    tap(&mut rt, "try-again");
    assert!(has(&rt, "home-loading"), "the button starts a read");
    fake.come_back();
    fake.release_reads();
    until(&mut rt, home_settled);
    assert!(has(&rt, "channel-general"));
}

#[test]
fn changing_address_from_settings_can_be_cancelled() {
    let fake = Arc::new(Fake::console());
    for (size, gear, drawing) in [
        (PHONE, "home-settings", "field-change-phone"),
        (MAC, "side-settings", "field-change-mac"),
    ] {
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(|st, _| ui::home::refresh(st));
        until(&mut rt, home_settled);
        tap(&mut rt, gear);
        until(
            &mut rt,
            |st| matches!(st.top(), ui::Screen::Settings(s) if s.read.is_some()),
        );
        tap(&mut rt, "settings-address");
        assert!(has(&rt, "back"), "Settings can be returned to");
        compare(&mut rt, drawing);
        type_address(&mut rt, "other.example.ts.net");
        if size == PHONE {
            tap(&mut rt, "back");
        } else {
            press(&mut rt, Key::Escape);
        }
        rt.settle_all();
        rt.frame(1.0 / 60.0);
        assert!(has(&rt, "settings-address"), "back returns to Settings");
        assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
    }
}

#[test]
fn a_changed_origin_that_fails_leaves_the_kept_one() {
    let fake = Arc::new(Fake::silent());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until_within(&mut rt, Duration::from_secs(60), home_settled);
    tap(&mut rt, "change-address");
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).contains(&KEPT.to_owned()),
        "the field holds the kept origin"
    );

    type_address(&mut rt, "other.example.ts.net");
    tap(&mut rt, "connect");
    until(&mut rt, field_settled);
    assert!(
        texts(&rt).contains(&"Could not reach Yard at https://other.example.ts.net".to_owned())
    );
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));

    fake.come_back();
    tap(&mut rt, "connect");
    until(&mut rt, field_settled);
    assert_eq!(
        read(&mut rt, State::kept).as_deref(),
        Some("https://other.example.ts.net")
    );
    assert!(has(&rt, "home"));
}

/// A console whose first read waits at a gate, and answers nothing once let through; every
/// later read is answered at once from the fixtures.
struct GatedFirst {
    reads: AtomicUsize,
    nav_reads: AtomicUsize,
    open: Mutex<bool>,
    opened: Condvar,
}

impl GatedFirst {
    fn new() -> GatedFirst {
        GatedFirst {
            reads: AtomicUsize::new(0),
            nav_reads: AtomicUsize::new(0),
            open: Mutex::new(false),
            opened: Condvar::new(),
        }
    }

    fn let_through(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }

    fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

impl Fetch for GatedFirst {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if !url.ends_with("/api/system")
            && !url.ends_with("/api/skills")
            && !url.ends_with("/api/owner-availability")
        {
            self.reads.fetch_add(1, Ordering::SeqCst);
        }
        if !url.ends_with("/api/nav") || self.nav_reads.fetch_add(1, Ordering::SeqCst) > 0 {
            return Fake::console().get(url);
        }
        let open = self.open.lock().unwrap();
        let (_open, timeout) = self
            .opened
            .wait_timeout_while(open, Duration::from_secs(10), |open| !*open)
            .unwrap();
        assert!(!timeout.timed_out(), "the gate was never opened");
        Err(NoAnswer)
    }
}

#[test]
fn an_answer_to_an_older_read_does_not_replace_a_newer_one() {
    let gate = Arc::new(GatedFirst::new());
    let mut rt = headless(
        ui::app(
            Arc::clone(&gate) as _,
            kept(KEPT),
            device(PHONE, Profile::None),
        ),
        PHONE,
    );
    rt.frame(0.0);
    // Hold the first nav regardless of which parallel request arrives first.
    rt.update(|st, _| ui::home::refresh(st));
    let start = Instant::now();
    while gate.nav_reads.load(Ordering::SeqCst) == 0 {
        rt.frame(1.0 / 60.0);
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the first read never reached the gate"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, |st| st.landed >= 1);
    assert!(has(&rt, "channel-general"), "the newer read is shown");
    // Let the older read, which found no answer, land after it.
    gate.let_through();
    until(&mut rt, |st| st.landed >= 2 && gate.reads() >= 6);
    // Each read asks the nav, Needs you and the inbox at once (t-1189): one of the first's three
    // failed at the gate, and the newer one asked all three.
    assert_eq!(gate.reads(), 6);
    assert!(has(&rt, "channel-general"), "{:?}", texts(&rt));
    assert!(!has(&rt, "home-error"));
}

#[test]
fn an_answer_to_a_read_made_before_the_field_opened_changes_nothing() {
    let gate = Arc::new(GatedFirst::new());
    let mut rt = headless(
        ui::app(
            Arc::clone(&gate) as _,
            kept(KEPT),
            device(PHONE, Profile::None),
        ),
        PHONE,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    rt.update(|st, _| ui::field::change_address(st));
    rt.frame(1.0 / 60.0);
    gate.let_through();
    until(&mut rt, |st| st.landed == 1);
    assert!(has(&rt, "address") && !has(&rt, "home"));
}

#[test]
fn a_typed_address_reaches_the_field() {
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    assert!(texts(&rt).contains(&"yard.example.ts.net".to_owned()));
    // Typing again replaces what is held.
    type_address(&mut rt, "other.example.ts.net");
    assert!(texts(&rt).contains(&"other.example.ts.net".to_owned()));
    assert!(!texts(&rt).contains(&"yard.example.ts.net".to_owned()));
}

#[test]
fn enter_in_the_field_connects() {
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    press(&mut rt, Key::Enter);
    until(&mut rt, field_settled);
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
    assert!(has(&rt, "home"));
}

/// Settings that cannot be saved: a file stands where their folder should be.
fn unsavable(tag: &str) -> (Prefs, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("yard-app-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "").unwrap();
    (Prefs::at(blocker.join("prefs.json")), dir)
}

#[test]
fn an_address_that_cannot_be_saved_is_not_kept_and_the_field_stays() {
    let (prefs, dir) = unsavable("first");
    let mut rt = runtime(&Arc::new(Fake::console()), prefs, PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    tap(&mut rt, "connect");
    until(&mut rt, field_settled);
    assert!(texts(&rt).contains(&"Could not save the address".to_owned()));
    assert!(has(&rt, "address") && !has(&rt, "home"));
    assert_eq!(read(&mut rt, State::kept), None);
    std::fs::remove_dir_all(dir).ok();
}

#[test]
fn a_changed_address_that_cannot_be_saved_leaves_the_kept_one() {
    let (mut prefs, dir) = unsavable("changed");
    // Prefs holds a value that failed to save for the run: this stands for the kept origin.
    prefs.set("origin", KEPT).unwrap_err();
    let mut rt = runtime(&Arc::new(Fake::console()), prefs, PHONE);
    rt.update(|st, _| ui::field::change_address(st));
    rt.frame(1.0 / 60.0);
    type_address(&mut rt, "other.example.ts.net");
    tap(&mut rt, "connect");
    until(&mut rt, field_settled);
    assert!(texts(&rt).contains(&"Could not save the address".to_owned()));
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
    std::fs::remove_dir_all(dir).ok();
}
