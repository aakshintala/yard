//! The web showcase opens its Home, settings, tickets, channels and threads.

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
    let size = (1200.0, 1500.0);
    let app = super::app(Arc::new(Sample), prefs(), device_for(size));
    let mut rt = launched(app, size);

    // Home combines the sidebar and General channel reads.
    shows(&mut rt, "Orchard");
    shows(
        &mut rt,
        "Each channel starts with one ticket now. This room holds the news for all three.",
    );
    if let Some(dir) = crate::shots::dir() {
        crate::shots::write(&mut rt, &dir, "showcase-home");
    }

    rt.update(|st, _| settings::open(st));
    shows(&mut rt, "Files");
    rt.update(|st, _| tickets::open(st));
    shows(&mut rt, "Choose the first garden");
    rt.update(|st, _| ticket::open(st, "t-103".into()));
    shows(&mut rt, "Name the welcome choice");
    shows(&mut rt, "Merged after 1 review round.");
    crate::ui_tests::click(&mut rt, "ticket-tab-activity");
    shows(&mut rt, "Check");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    crate::ui_tests::click(&mut rt, "ticket-expand");
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    if let Some(dir) = crate::shots::dir() {
        crate::shots::write(&mut rt, &dir, "showcase-ticket-history");
    }
    rt.update(|st, _| {
        channel::open(
            st,
            channel::Place::Channel(
                crate::client::topics::Channel::Work("orchard".into()),
                "Orchard".into(),
            ),
        )
    });
    shows(
        &mut rt,
        "We decided to offer a quiet start, with the tour available whenever needed.",
    );
    rt.update(|st, _| thread::open(st, ORIGIN.into(), 1, "Opened".into()));
    shows(&mut rt, "Should the first garden feature herbs or flowers?");
}
