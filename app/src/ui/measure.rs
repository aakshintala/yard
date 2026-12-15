//! `--measure-state` (`app-footprint.md`, How to measure, step 4): once Home's first read lands,
//! the app puts its own window in the state asked for and stays there, and says so in one line
//! on stderr so a script knows when to start measuring. No key press and no Accessibility
//! permission is needed: the app acts on its own window.

use rune::{ScrollGlide, Spring, Tx};

use super::channel::{self, Place};
use super::{Screen, State, home};
use crate::client::nav::Nav;
use crate::client::topics;
use crate::flags::Measure;

/// How long one trip from the foot to the top, or back, takes.
const TRIP: f32 = 4.0;
/// A trip starts this often: the glide has settled before the next one turns it round.
const EVERY: f64 = 5.0;
/// Past any channel's foot; a scroll offset is clamped to the content.
const FOOT: f32 = 1.0e9;

pub struct Run {
    state: Measure,
    step: Step,
    /// Tests only: the window asks made and the line said, in order.
    #[cfg(test)]
    log: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// Home's first read has not landed.
    Waiting,
    /// Scrolling only: the channel is open and its threads are being read.
    Opened,
    /// In the state. For scrolling, the next trip's start, and whether it goes up.
    In { next: f64, up: bool },
}

impl Run {
    pub fn new(state: Measure) -> Run {
        Run {
            state,
            step: Step::Waiting,
            #[cfg(test)]
            log: Vec::new(),
        }
    }
}

/// Moves the measurement on, from the frame's poll. True when the drawing changes.
pub(super) fn step(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(run) = st.measure.as_ref() else {
        return false;
    };
    let (state, at) = (run.state, run.step);
    match at {
        Step::Waiting => {
            let Some(nav) = home::nav_now(st) else {
                return false;
            };
            match state {
                Measure::Hidden => {
                    if let Some(handle) = &st.handle {
                        handle.hide();
                    }
                    note(st, "hide");
                    enter(
                        st,
                        Step::In {
                            next: 0.0,
                            up: true,
                        },
                    );
                    false
                }
                Measure::Minimised => {
                    tx.minimize();
                    note(st, "minimise");
                    enter(
                        st,
                        Step::In {
                            next: 0.0,
                            up: true,
                        },
                    );
                    false
                }
                Measure::Scrolling => {
                    let place = longest(nav);
                    channel::open(st, place);
                    set(st, Step::Opened);
                    true
                }
            }
        }
        Step::Opened => {
            if !channel_read(st) {
                return false;
            }
            enter(
                st,
                Step::In {
                    next: now,
                    up: true,
                },
            );
            step(st, now, tx)
        }
        Step::In { next, up } => {
            if state != Measure::Scrolling {
                return false;
            }
            if now < next {
                tx.wake_at(next);
                return false;
            }
            let y = if up { 0.0 } else { FOOT };
            let glide = ScrollGlide::new()
                .spring(Spring::new(TRIP, 0.0))
                .pre_jump(false);
            tx.scroll_to_glide("channel-list", 0.0, y, glide);
            let next = now + EVERY;
            tx.wake_at(next);
            set(st, Step::In { next, up: !up });
            true
        }
    }
}

fn set(st: &mut State, step: Step) {
    if let Some(run) = st.measure.as_mut() {
        run.step = step;
    }
}

/// Enters the state, and says so once on stderr.
fn enter(st: &mut State, step: Step) {
    if let Some(name) = st.measure.as_ref().map(|r| r.state.name()) {
        note(st, "say");
        eprintln!("yard-app: measuring {name}");
    }
    set(st, step);
}

/// Tests only: records what the run did, in order.
fn note(st: &mut State, what: &'static str) {
    #[cfg(test)]
    if let Some(run) = st.measure.as_mut() {
        run.log.push(what);
    }
    #[cfg(not(test))]
    let _ = (st, what);
}

/// The listed channel with the most open threads: General, or a piece of work or stream.
fn longest(nav: &Nav) -> Place {
    let general = (
        nav.general.open,
        Place::Channel(topics::Channel::General, "General".into()),
    );
    nav.works
        .iter()
        .filter(|w| !w.hidden)
        .map(|w| {
            let channel = topics::Channel::Work(w.slug.clone());
            (w.open, Place::Channel(channel, w.name.clone()))
        })
        .fold(general, |best, w| if w.0 > best.0 { w } else { best })
        .1
}

/// The open channel's threads have been read.
fn channel_read(st: &State) -> bool {
    st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Channel(c) if matches!(c.read, channel::Read::Ready)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::nav::{Counts, Work};

    fn work(slug: &str, open: u32, hidden: bool) -> Work {
        Work {
            slug: slug.into(),
            name: slug.into(),
            kind: "work".into(),
            open,
            needs_you: 0,
            unread: 0,
            last_at: None,
            hidden,
        }
    }

    fn nav(general: u32, works: Vec<Work>) -> Nav {
        let mut nav: Nav = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
        nav.general = Counts {
            open: general,
            needs_you: 0,
            unread: 0,
            last_at: None,
        };
        nav.works = works;
        nav
    }

    fn slug(place: Place) -> Option<String> {
        match place {
            Place::Channel(topics::Channel::Work(slug), _) => Some(slug),
            _ => None,
        }
    }

    /// With `scrolling`, the app waits for Home, opens the longest channel, and once its threads
    /// are read starts its trips, turning round each time.
    #[test]
    fn scrolling_opens_the_longest_channel_and_turns_round() {
        use std::sync::Arc;

        use crate::fixtures::Fake;
        use crate::ui_tests::{KEPT, PHONE, kept, runtime, until};

        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| st.measure = Some(Run::new(Measure::Scrolling)));
        rt.update(|st, _| home::refresh(st));
        let step = |st: &State| st.measure.as_ref().map(|r| r.step);
        until(&mut rt, |st| {
            matches!(step(st), Some(Step::In { up: false, .. }))
        });
        until(&mut rt, |st| {
            matches!(step(st), Some(Step::In { up: true, .. }))
        });
        until(&mut rt, |st| matches!(st.top(), Screen::Channel(_)));
    }

    /// A runtime on the fixture console, Home not yet read, with `state` measured.
    fn measuring(state: Measure) -> rune::Runtime<State> {
        measuring_with(state, |_| ())
    }

    fn measuring_with(
        state: Measure,
        serve: impl FnOnce(&crate::fixtures::Fake),
    ) -> rune::Runtime<State> {
        use std::sync::Arc;

        use crate::fixtures::Fake;
        use crate::ui_tests::{KEPT, PHONE, kept, runtime};

        let fake = Arc::new(Fake::console());
        serve(&fake);
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        rt.update(|st, _| st.measure = Some(Run::new(state)));
        rt
    }

    fn log(rt: &mut rune::Runtime<State>) -> Vec<&'static str> {
        crate::ui_tests::read(rt, |st| st.measure.as_ref().unwrap().log.clone())
    }

    /// `hidden` and `minimised` each ask the window once, only after Home's first read, and say
    /// the line after the ask, so a script that waits for the line measures the state.
    #[test]
    fn hidden_and_minimised_ask_their_window_op_once_after_the_first_read() {
        use crate::ui_tests::{home_settled, until};

        for (state, op) in [(Measure::Hidden, "hide"), (Measure::Minimised, "minimise")] {
            let mut rt = measuring(state);
            // Before Home has read, nothing is asked or said.
            for _ in 0..5 {
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(
                log(&mut rt),
                Vec::<&str>::new(),
                "{state:?} before the read"
            );
            rt.update(|st, _| home::refresh(st));
            until(&mut rt, home_settled);
            until(&mut rt, |st| !st.measure.as_ref().unwrap().log.is_empty());
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
            assert_eq!(log(&mut rt), [op, "say"], "{state:?}");
        }
    }

    /// `scrolling` moves the viewport of the open channel's list from its foot to its top and
    /// back, over and over: the offset follows the trips, not just the run's own bookkeeping.
    #[test]
    fn scrolling_moves_the_channel_list_from_foot_to_top_and_back() {
        use crate::ui_tests::until;

        // The longest listed channel (flaky-tests) holds 30 threads: more than a phone shows.
        let mut all: serde_json::Value =
            serde_json::from_str(crate::fixtures::topics::THREADS).unwrap();
        let first = all["topics"][0].clone();
        let rows: Vec<_> = (1000..1030)
            .map(|id| {
                let mut t = first.clone();
                t["id"] = id.into();
                t["work"] = "flaky-tests".into();
                t
            })
            .collect();
        all["topics"] = rows.into();
        let page = crate::fixtures::topics::page(&all.to_string(), "work=flaky-tests");
        let mut rt = measuring_with(Measure::Scrolling, |fake| {
            fake.serve("/api/topics?work=flaky-tests&state=any&order=started", page)
        });
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| {
            matches!(st.measure.as_ref().map(|r| r.step), Some(Step::In { .. }))
        });
        let offset =
            |rt: &mut rune::Runtime<State>| rt.scroll_offset_f64("channel-list").map(|o| o.1);
        let foot = rt.scroll_max_f64("channel-list").map_or(0.0, |m| m.1);
        assert!(foot > 100.0, "the channel is long enough to scroll: {foot}");
        // Where the list rests over three trips' time: each end it reaches, in order.
        let mut ends: Vec<&str> = Vec::new();
        for _ in 0..(3.0 * EVERY * 60.0) as usize + 60 {
            rt.frame(1.0 / 60.0);
            let end = match offset(&mut rt) {
                Some(y) if y < 1.0 => "top",
                Some(y) if y > foot - 1.0 => "foot",
                _ => continue,
            };
            if ends.last() != Some(&end) {
                ends.push(end);
            }
        }
        // The list reaches the foot, the top and the foot again (or the reverse), not once.
        assert!(
            ends.len() >= 3 && ends.windows(2).all(|w| w[0] != w[1]),
            "{ends:?}"
        );
        assert!(ends.contains(&"top") && ends.contains(&"foot"), "{ends:?}");
    }

    #[test]
    fn the_longest_listed_channel_is_scrolled() {
        let works = vec![
            work("a", 3, false),
            work("b", 9, false),
            work("c", 20, true),
        ];
        assert_eq!(slug(longest(&nav(5, works))), Some("b".into()));
        assert_eq!(slug(longest(&nav(12, vec![work("a", 3, false)]))), None);
    }
}
