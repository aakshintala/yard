//! The web build's sample data opens the screens its fixtures hold (app.md, "The web").

use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::Runtime;

use crate::sample::{ORIGIN, Sample, prefs};
use crate::ui_tests::{device_for, launched, texts};

use super::{State, channel, settings, thread, ticket, tickets};

/// Draws frames until `words` are on the screen: a read runs off the UI thread and lands on a
/// frame.
#[track_caller]
fn shows(rt: &mut Runtime<State>, words: &str) {
    let start = Instant::now();
    loop {
        rt.frame(1.0 / 60.0);
        let drawn = texts(rt);
        if drawn.iter().any(|t| t == words) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "{words:?} never drew: {drawn:?}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn sample_home_starts_its_read_on_launch() {
    let size = (1200.0, 900.0);
    let app = super::app(Arc::new(Sample), prefs(), device_for(size));
    let mut rt = launched(app, size);
    let start = Instant::now();
    loop {
        rt.frame(0.0);
        let mut started = false;
        rt.update(|st, _| started = st.attempt > 0);
        if started {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "Home must start its first read on launch"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn settings_tickets_a_ticket_a_channel_and_a_thread_open_on_the_sample_data() {
    let size = (1200.0, 900.0);
    let app = super::app(Arc::new(Sample), prefs(), device_for(size));
    let mut rt = launched(app, size);

    // Home, with the General channel beside it.
    shows(&mut rt, "Fiber cutover");
    shows(
        &mut rt,
        "The failing check is the socket test on Linux. It started with the merge at 15:37.",
    );

    // Each line below is drawn by its screen alone, from that screen's own read.
    rt.update(|st, _| settings::open(st));
    shows(&mut rt, "240 MB of 4.7 GB used");
    rt.update(|st, _| tickets::open(st));
    shows(
        &mut rt,
        "Status bar shows the git branch of the focused pane",
    );
    rt.update(|st, _| ticket::open(st, "t-33".into()));
    shows(&mut rt, "Merged 2 Dec 08:14 after 1 review round.");
    rt.update(|st, _| channel::open(st, channel::Place::Role("coordinator".into())));
    shows(&mut rt, "About two hours.");
    rt.update(|st, _| thread::open(st, ORIGIN.into(), 10, "Opened".into()));
    shows(&mut rt, "rollout-plan.pdf");
}
