//! Home refreshes, polling, counts and read failures.

use crate::client::{Answer, Fetch, NoAnswer};
use crate::fixtures::Fake;
use crate::profile::Profile;
use crate::ui::home::Read;
use crate::ui::{self, Screen, State};
use crate::ui_tests::*;
use rune::Runtime;
use rune::prefs::Prefs;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[test]
fn the_lists_are_read_again_every_ten_seconds() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    let home_reads = || {
        fake.asked()
            .iter()
            .filter(|url| {
                !url.ends_with("/api/system")
                    && !url.ends_with("/api/skills")
                    && !url.ends_with("/api/owner-availability")
            })
            .count()
    };
    let before = home_reads();
    assert_eq!(before, 3);
    rt.frame(5.0);
    assert_eq!(home_reads(), before, "not before ten seconds");
    rt.frame(5.5);
    until(&mut rt, |st| st.landed == 2);
    assert_eq!(home_reads(), before + 3);
}

#[test]
fn a_pull_past_the_top_reads_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    // System prefetch and the pack's read are independent of the pull.
    let home_reads = || {
        fake.asked()
            .iter()
            .filter(|url| {
                !url.ends_with("/api/system")
                    && !url.ends_with("/api/skills")
                    && !url.ends_with("/api/owner-availability")
            })
            .count()
    };
    let before = home_reads();
    pull_down(&mut rt);
    until(&mut rt, |st| st.landed == 2);
    assert_eq!(home_reads(), before + 3, "one pull reads once");
}

/// A finger dragged down 360 points from near the top of the window, then lifted.
pub(crate) fn pull_down(rt: &mut Runtime<State>) {
    pull_down_at(rt, 200.0, 200.0);
}

/// A finger dragged 360 points from `(x, y)`, then lifted.
pub(crate) fn pull_down_at(rt: &mut Runtime<State>, x: f32, y: f32) {
    let t = 1.0;
    rt.touch(1, rune::TouchPhase::Started, x, y, t);
    for i in 1..=12 {
        rt.touch(
            1,
            rune::TouchPhase::Moved,
            x,
            y + 30.0 * i as f32,
            t + 0.02 * i as f64,
        );
        rt.frame(1.0 / 60.0);
    }
    rt.touch(1, rune::TouchPhase::Ended, x, y + 360.0, t + 0.3);
}

/// Home with nothing owed and no channel or role listed, so its rows fit the phone.
fn nearly_empty(path: &str, body: &mut serde_json::Value) {
    if path.ends_with("/api/nav") {
        body["works"] = serde_json::json!([]);
        body["direct"] = serde_json::json!([]);
    }
    if path.ends_with("/api/needs-you") {
        body["alerts"] = serde_json::json!([]);
        body["topics"] = serde_json::json!([]);
    }
}

#[test]
fn a_list_shorter_than_its_view_can_be_pulled_to_read_again() {
    let mut rt = home_over(&Console::new(nearly_empty), PHONE);
    let before = read(&mut rt, |st| st.landed);
    let max = rt
        .scroll_max_f64("home-list")
        .expect("Home's list scrolls")
        .1;
    assert_eq!(max, 0.0, "the rows fit, with no extra point to pan");
    pull_down(&mut rt);
    // Frames a tenth of a millisecond apart, so the ten-second clock cannot be what reads.
    let start = Instant::now();
    while read(&mut rt, |st| st.landed) == before {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the pull read again"
        );
        rt.frame(1e-4);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Reads Home again and waits for its answer to land.
fn reread(rt: &mut Runtime<State>) {
    rt.update(|st, _| ui::home::refresh(st));
    until(rt, home_settled);
}

#[test]
fn a_failed_needs_you_read_is_not_an_empty_inbox() {
    // Needs you shows the failure, not an empty list, and Try again reads it.
    let console = Console::new(unedited);
    console.fail(&["/api/needs-you"]);
    let mut rt = home_over(&console, WIDE);
    crate::ui_tests::inbox(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-error"), "{:?}", texts(&rt));
    assert!(!texts(&rt).contains(&"Nothing needs you".to_owned()));
    // Trying again, with the console back, reads it.
    console.fail(&[]);
    crate::ui_tests::click(&mut rt, "needs-try-again");
    until(&mut rt, home_settled);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "unread-2"), "{:?}", texts(&rt));
}

#[test]
fn a_needs_you_read_that_fails_later_keeps_the_last_list() {
    let console = Console::new(unedited);
    let mut rt = home_over(&console, WIDE);
    console.fail(&["/api/needs-you"]);
    reread(&mut rt);
    crate::ui_tests::inbox(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "unread-2") && !has(&rt, "needs-error"));
    assert!(!texts(&rt).contains(&"Nothing needs you".to_owned()));
    // The nav is read all the same: it is the read that must answer.
    let mut rt = home_over(&console, WIDE);
    crate::ui_tests::inbox(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "needs-error"), "never read: {:?}", texts(&rt));
    console.fail(&[]);
    reread(&mut rt);
    console.fail(&["/api/needs-you"]);
    reread(&mut rt);
    crate::ui_tests::inbox(&mut rt);
    rt.frame(1.0 / 60.0);
    assert!(
        has(&rt, "unread-2"),
        "the Needs you list is the last one read"
    );
}

/// The open count Home's Tickets row shows, if any, with Home drawn.
fn open_count(rt: &mut Runtime<State>) -> Option<u32> {
    read(rt, |st| match st.top() {
        Screen::Home(h) => match &h.read {
            Read::Ready(lists) => lists.tickets,
            _ => None,
        },
        _ => None,
    })
}

/// While set, the nav [`nav_counts_or_not`] edits gives no `open_tickets`, as an older `yardd`.
static NO_COUNT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

fn nav_counts_or_not(url: &str, body: &mut serde_json::Value) {
    if url.ends_with("/api/nav") && NO_COUNT.load(std::sync::atomic::Ordering::SeqCst) {
        body.as_object_mut().unwrap().remove("open_tickets");
    }
}

#[test]
fn the_tickets_row_counts_open_tickets_from_the_nav_and_keeps_the_last_count() {
    use std::sync::atomic::Ordering::SeqCst;
    let open = crate::client::nav::get(&*Arc::new(Fake::console()), KEPT)
        .unwrap()
        .open_tickets
        .unwrap();
    assert!(open > 0);
    let console = Console::new(nav_counts_or_not);
    NO_COUNT.store(true, SeqCst);
    let mut rt = home_over(&console, PHONE);
    assert_eq!(open_count(&mut rt), None);
    assert!(has(&rt, "home-tickets"), "the row is drawn with no count");
    NO_COUNT.store(false, SeqCst);
    reread(&mut rt);
    assert_eq!(open_count(&mut rt), Some(open));
    assert!(texts(&rt).contains(&open.to_string()), "{:?}", texts(&rt));
    NO_COUNT.store(true, SeqCst);
    reread(&mut rt);
    assert_eq!(open_count(&mut rt), Some(open));
}

#[test]
fn homes_poll_requests_no_ticket_list() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    // Two more timed reads.
    for _ in 0..2 {
        rt.frame(ui::home::EVERY + 0.1);
        until(&mut rt, home_settled);
    }
    let navs = fake
        .asked()
        .iter()
        .filter(|u| u.ends_with("/api/nav"))
        .count();
    assert!(navs >= 3, "{:?}", fake.asked());
    assert!(
        !fake.asked().iter().any(|u| u.ends_with("/api/tickets")),
        "{:?}",
        fake.asked()
    );
    assert_eq!(open_count(&mut rt), Some(11));
}

fn nav_owes_eleven(url: &str, body: &mut serde_json::Value) {
    if url.ends_with("/api/nav") {
        body["needs_you"] = 11.into();
    }
}

#[test]
fn the_inbox_count_is_the_navs_needs_you_not_the_topic_rows() {
    // Needs you lists fewer topics than `nav.needs_you`, which also counts what else is owed.
    let console = Console::new(nav_owes_eleven);
    let rt = home_over(&console, WIDE);
    let t = texts(&rt);
    assert!(t.contains(&"11".to_owned()), "{t:?}");
}

fn on_the_address_screen_rt() -> Runtime<State> {
    runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE)
}

#[test]
fn the_deadline_moves_on_with_no_home_to_read() {
    let mut rt = on_the_address_screen_rt();
    assert!(has(&rt, "field"));
    rt.frame(1.0 / 60.0);
    let first = read(&mut rt, State::due).expect("a deadline is set");
    rt.frame(first + 1.0);
    let moved = read(&mut rt, State::due).expect("a deadline is set");
    assert!(
        moved > first + 1.0,
        "{first} then {moved}: still in the past"
    );
    // The next frame does not take the same step again.
    rt.frame(1.0 / 60.0);
    assert_eq!(read(&mut rt, State::due), Some(moved));
}

/// A console whose first read waits at a gate, then answers from the fixtures like the rest.
struct SlowFirst {
    reads: AtomicUsize,
    nav_reads: AtomicUsize,
    open: Mutex<bool>,
    opened: Condvar,
}

impl SlowFirst {
    fn let_through(&self) {
        *self.open.lock().unwrap() = true;
        self.opened.notify_all();
    }
}

impl Fetch for SlowFirst {
    fn get(&self, url: &str) -> Result<Answer, NoAnswer> {
        if !url.ends_with("/api/system")
            && !url.ends_with("/api/skills")
            && !url.ends_with("/api/owner-availability")
        {
            self.reads.fetch_add(1, Ordering::SeqCst);
        }
        if url.ends_with("/api/nav") && self.nav_reads.fetch_add(1, Ordering::SeqCst) == 0 {
            let open = self.open.lock().unwrap();
            let (_open, timeout) = self
                .opened
                .wait_timeout_while(open, Duration::from_secs(10), |open| !*open)
                .unwrap();
            assert!(!timeout.timed_out(), "the gate was never opened");
        }
        Fake::console().get(url)
    }
}

#[test]
fn a_read_that_has_not_landed_is_not_superseded_by_the_schedule() {
    let slow = Arc::new(SlowFirst {
        reads: AtomicUsize::new(0),
        nav_reads: AtomicUsize::new(0),
        open: Mutex::new(false),
        opened: Condvar::new(),
    });
    let mut rt = headless(
        ui::app(
            Arc::clone(&slow) as _,
            kept(KEPT),
            device(PHONE, Profile::None),
        ),
        PHONE,
    );
    rt.frame(0.0);
    rt.update(|st, _| ui::home::refresh(st));
    let start = Instant::now();
    while slow.reads.load(Ordering::SeqCst) < 3 || slow.nav_reads.load(Ordering::SeqCst) == 0 {
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the first batch did not start"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    // Ten seconds pass with the first nav still out.
    rt.frame(10.5);
    // The first batch asks its three reads at once (t-1189); none of a second batch.
    assert_eq!(
        slow.reads.load(Ordering::SeqCst),
        3,
        "no second batch while the first is out"
    );
    slow.let_through();
    until(&mut rt, home_settled);
    assert!(
        has(&rt, "channel-general"),
        "the first read's answer is drawn"
    );
    assert_eq!(
        slow.reads.load(Ordering::SeqCst),
        3,
        "one batch of three reads"
    );
}
