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
    if let Some(run) = &st.measure {
        eprintln!("yard-app: measuring {}", run.state.name());
    }
    set(st, step);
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
