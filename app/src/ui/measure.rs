//! `--measure-state` (`app-footprint.md`, How to measure, step 4): once Home's first read lands,
//! the app puts its own window in the state asked for and stays there, and says so in one line
//! on stderr so a script knows when to start measuring. The line comes only after the state is
//! entered: a hide or a minimise is a request Rune carries out after the handler, so the app asks,
//! then waits to see it done. No key press and no Accessibility permission is needed: the app
//! acts on its own window.
//!
//! `hidden` hides the window (Rune's `AppHandle::hide`), not the app as Command-H does: Rune has
//! no call for that (`app.md`, The toolkit), so the hidden footprint stays OPEN.
//!
//! `hidden` and `minimised` ask only once no frame has drawn for [`SETTLE`] after Home's first
//! read (a frame that draws moves the ask on, up to [`SETTLE_MAX`] after the read), as a person's
//! hide of an idle window is. Asked in the frame the read lands in, the
//! hide came while that frame's drawable was still in flight, and Rune's shrink on hide then left
//! two drawables, not one, in 4 of 6 runs (t-1012; `app-footprint.md`, Hidden and minimised).
//!
//! `scrolling` takes the longest channel that scrolls from its foot to its real top (every older
//! page read) and back, or exits 3 when no list scrolls. The window calls go through the [`Window`]
//! trait so a test records them.

use std::rc::Rc;

use rune::{AppHandle, ScrollGlide, Spring, Tx};

use super::channel::{self, Place};
use super::{State, home};
use crate::client::nav::Nav;
use crate::client::topics;
use crate::flags::Measure;

/// How long one trip from the foot to the top, or back, takes.
const TRIP: f32 = 4.0;
/// A trip starts this often: the glide has settled before the next one turns it round.
const EVERY: f64 = 5.0;
/// Past any channel's foot; a scroll offset is clamped to the content.
const FOOT: f32 = 1.0e9;
/// How often an ask that is not yet done, or a list not yet laid out, is looked at again.
const CHECK: f64 = 0.1;
/// A list that scrolls less than this (points) does not scroll.
const SCROLLS: f32 = 1.0;
/// How long after Home's first read a hide or a minimise is asked: the frames that draw the read
/// have been presented by then, so no drawable is in flight when the window goes.
pub(crate) const SETTLE: f64 = 5.0;
/// The longest a run waits for the drawing to be still, from Home's first read, before it asks
/// anyway: a screen that never stops changing must not leave a script waiting for the line.
const SETTLE_MAX: f64 = 30.0;

/// What the run does to the world: the window, the line on stderr and the exit. A test stands in
/// for it, since a headless runtime carries out no window request.
pub trait Window {
    fn hide(&self);
    fn minimise(&self, tx: &mut Tx);
    /// The window is minimised, as Rune reports it.
    fn minimised(&self) -> bool;
    /// One line to stderr, as `yard-app: <line>`.
    fn say(&self, line: &str);
    fn exit(&self, code: i32);
}

/// The app's own window.
struct Own(Option<AppHandle<State>>);

impl Window for Own {
    fn hide(&self) {
        if let Some(handle) = &self.0 {
            handle.hide();
        }
    }

    fn minimise(&self, tx: &mut Tx) {
        tx.minimize();
    }

    fn minimised(&self) -> bool {
        let minimised = self.0.as_ref().and_then(|h| h.is_minimized());
        minimised == Some(true)
    }

    fn say(&self, line: &str) {
        eprintln!("yard-app: {line}");
    }

    fn exit(&self, code: i32) {
        std::process::exit(code);
    }
}

pub struct Run {
    state: Measure,
    step: Step,
    /// Scrolling: the channels still to try, when the one open has a list that does not scroll.
    rest: Vec<Place>,
    window: Rc<dyn Window>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// Home's first read has not landed.
    Waiting,
    /// Scrolling only: a channel is open and its threads are being read and laid out.
    Opened,
    /// Hidden or minimised: Home has read, and the window is asked at `at`, once nothing has been
    /// drawn for [`SETTLE`]; a frame that draws moves `at` on, up to `by`.
    Settling { at: f64, by: f64 },
    /// Hidden or minimised: the window was asked, and is not yet seen in the state.
    Asked,
    /// Scrolling: in the state. The next trip's start, and whether it goes up.
    In { next: f64, up: bool },
    /// In the state and said so, or told that it cannot be entered: nothing more to do.
    Done,
}

impl Run {
    /// A run on the app's own window.
    pub fn new(state: Measure, handle: Option<AppHandle<State>>) -> Run {
        Run::on(state, Rc::new(Own(handle)))
    }

    pub fn on(state: Measure, window: Rc<dyn Window>) -> Run {
        Run {
            state,
            step: Step::Waiting,
            rest: Vec::new(),
            window,
        }
    }
}

/// A frame's poll changed the drawing at `now`: a hide or minimise waiting to be asked waits
/// [`SETTLE`] more from it, so it is never asked while a frame it drew may still be presented.
pub(super) fn drew(st: &mut State, now: f64, tx: &mut Tx) {
    let Some(run) = st.measure.as_mut() else {
        return;
    };
    if let Step::Settling { at, by } = &mut run.step {
        *at = (now + SETTLE).min(*by);
        tx.wake_at(*at);
    }
}

/// Moves the measurement on, from the frame's poll. True when the drawing changes.
pub(super) fn step(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(run) = st.measure.as_ref() else {
        return false;
    };
    let (state, at, window) = (run.state, run.step, Rc::clone(&run.window));
    match at {
        Step::Waiting => {
            let Some(nav) = home::nav_now(st) else {
                return false;
            };
            match state {
                Measure::Hidden | Measure::Minimised => {
                    let at = now + SETTLE;
                    set(
                        st,
                        Step::Settling {
                            at,
                            by: now + SETTLE_MAX,
                        },
                    );
                    tx.wake_at(at);
                    false
                }
                Measure::Scrolling => {
                    let mut order = by_length(nav);
                    let place = order.remove(0);
                    if let Some(run) = st.measure.as_mut() {
                        run.rest = order;
                    }
                    channel::open(st, place);
                    set(st, Step::Opened);
                    true
                }
            }
        }
        Step::Settling { at, .. } => {
            if now < at {
                tx.wake_at(at);
                return false;
            }
            if state == Measure::Hidden {
                window.hide();
            } else {
                window.minimise(tx);
                tx.wake_at(now + CHECK);
            }
            set(st, Step::Asked);
            false
        }
        Step::Opened => {
            let Some(([_, reach], more)) = channel::list_reach(st) else {
                tx.wake_at(now + CHECK);
                return false;
            };
            if reach >= SCROLLS {
                trip(st, now, true, tx);
                enter(st);
                return true;
            }
            // A list that fits may still have older pages to read; once they are all in and it
            // still fits, the next channel's list is tried, and only when none scrolls is the run
            // unavailable.
            tx.wake_at(now + CHECK);
            if more {
                return false;
            }
            let next = st
                .measure
                .as_mut()
                .and_then(|r| (!r.rest.is_empty()).then(|| r.rest.remove(0)));
            let Some(place) = next else {
                window.say("measuring scrolling: unavailable, no list scrolls");
                set(st, Step::Done);
                window.exit(3);
                return false;
            };
            channel::open(st, place);
            true
        }
        // Hidden is seen by `visible`, as Rune reports it; minimised is looked at again.
        Step::Asked => {
            if state == Measure::Minimised {
                if window.minimised() {
                    enter(st);
                } else {
                    tx.wake_at(now + CHECK);
                }
            }
            false
        }
        Step::In { next, up } => {
            if now < next {
                tx.wake_at(next);
                return false;
            }
            // The last trip went up: it turns round only with every older page read and the list
            // at its top, so while threads remain to be read, or a page that landed moved the
            // list down, it goes up again.
            if !up {
                match channel::list_reach(st) {
                    None => {
                        tx.wake_at(now + CHECK);
                        return false;
                    }
                    Some(([offset, _], more)) if more || offset >= SCROLLS => {
                        // The run asks for the older page itself, and does not depend on the
                        // list's layout noticing that a glide reached the top.
                        channel::top_shown(st);
                        trip(st, now, true, tx);
                        return true;
                    }
                    Some(_) => {}
                }
            }
            trip(st, now, up, tx);
            true
        }
        Step::Done => false,
    }
}

/// Rune reports the window shown or hidden: a hide that was asked is done.
pub(super) fn visible(st: &mut State, visible: bool) {
    let hidden_asked = st
        .measure
        .as_ref()
        .is_some_and(|r| r.state == Measure::Hidden && r.step == Step::Asked);
    if hidden_asked && !visible {
        enter(st);
    }
}

/// Starts a trip of the list to the top, or to the foot, and the next one a little after it has
/// settled.
fn trip(st: &mut State, now: f64, up: bool, tx: &mut Tx) {
    let y = if up { 0.0 } else { FOOT };
    let glide = ScrollGlide::new()
        .spring(Spring::new(TRIP, 0.0))
        .pre_jump(false);
    tx.scroll_to_glide("channel-list", 0.0, y, glide);
    let next = now + EVERY;
    tx.wake_at(next);
    set(st, Step::In { next, up: !up });
}

fn set(st: &mut State, step: Step) {
    if let Some(run) = st.measure.as_mut() {
        run.step = step;
    }
}

/// The state is entered: says so once on stderr. Scrolling stays in its trips.
fn enter(st: &mut State) {
    let Some(run) = st.measure.as_mut() else {
        return;
    };
    run.window.say(&format!("measuring {}", run.state.name()));
    if !matches!(run.step, Step::In { .. }) {
        run.step = Step::Done;
    }
}

/// The listed channels, the one with the most open threads first: General, and each piece of work
/// or stream not hidden. Open threads are only a guide to length, since a list holds closed
/// threads too, so the run tries them in turn.
fn by_length(nav: &Nav) -> Vec<Place> {
    let general = (
        nav.general.open,
        Place::Channel(topics::Channel::General, "General".into()),
    );
    let works = nav.works.iter().filter(|w| !w.hidden).map(|w| {
        let channel = topics::Channel::Work(w.slug.clone());
        (w.open, Place::Channel(channel, w.name.clone()))
    });
    let mut all: Vec<_> = std::iter::once(general).chain(works).collect();
    all.sort_by_key(|(open, _)| std::cmp::Reverse(*open));
    all.into_iter().map(|(_, place)| place).collect()
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use super::*;
    use crate::client::nav::{Counts, Work};
    use crate::ui::Screen;
    use crate::ui_tests::{KEPT, PHONE, home_settled, kept, read, runtime, until_within};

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

    /// What the run asked of the world, in order, and what the world says back.
    #[derive(Default)]
    struct Rec {
        said: RefCell<Vec<String>>,
        asked: RefCell<Vec<&'static str>>,
        minimised: Cell<bool>,
        exit: Cell<Option<i32>>,
    }

    impl Window for Rec {
        fn hide(&self) {
            self.asked.borrow_mut().push("hide");
        }
        fn minimise(&self, _: &mut Tx) {
            self.asked.borrow_mut().push("minimise");
        }
        fn minimised(&self) -> bool {
            self.minimised.get()
        }
        fn say(&self, line: &str) {
            self.said.borrow_mut().push(line.to_owned());
        }
        fn exit(&self, code: i32) {
            self.exit.set(Some(code));
        }
    }

    type Rt = rune::Runtime<State>;

    /// A wait of a minute: these runs read twice, and the whole suite on a busy host has taken
    /// longer than the 10 seconds `ui_tests::until` allows.
    fn until(rt: &mut Rt, done: impl Fn(&State) -> bool) {
        until_within(rt, std::time::Duration::from_secs(60), done);
    }

    /// A runtime on the fixture console, Home not yet read, with `state` measured on a recorder.
    fn measuring(state: Measure, serve: impl FnOnce(&crate::fixtures::Fake)) -> (Rt, Rc<Rec>) {
        use std::sync::Arc;

        let fake = Arc::new(crate::fixtures::Fake::console());
        serve(&fake);
        let mut rt = runtime(&fake, kept(KEPT), PHONE);
        let rec = Rc::new(Rec::default());
        let window = Rc::clone(&rec);
        rt.update(|st, _| st.measure = Some(Run::on(state, window)));
        (rt, rec)
    }

    fn step_of(rt: &mut Rt) -> Step {
        read(rt, |st| st.measure.as_ref().unwrap().step)
    }

    fn frames(rt: &mut Rt, n: usize) {
        for _ in 0..n {
            rt.frame(1.0 / 60.0);
        }
    }

    /// `n` threads in `work`, ids from 1000, served as the console pages them: 30 to a page, the
    /// newest first, each page naming the one older.
    fn serve_threads(fake: &crate::fixtures::Fake, work: &str, n: i64) {
        let mut all: serde_json::Value =
            serde_json::from_str(crate::fixtures::topics::THREADS).unwrap();
        let first = all["topics"][0].clone();
        let rows: Vec<_> = (1000..1000 + n)
            .map(|id| {
                let mut t = first.clone();
                t["id"] = id.into();
                t["work"] = work.into();
                t
            })
            .collect();
        all["topics"] = rows.into();
        let all = all.to_string();
        let mut before: Option<i64> = None;
        loop {
            let (query, tail) = match before {
                None => (format!("work={work}"), String::new()),
                Some(id) => (format!("work={work}&before={id}"), format!("&before={id}")),
            };
            let page = crate::fixtures::topics::page(&all, &query);
            let next =
                serde_json::from_str::<serde_json::Value>(&page).unwrap()["next_before"].as_i64();
            fake.serve(
                &format!("/api/topics?work={work}&state=any&order=started{tail}"),
                page,
            );
            match next {
                Some(id) => before = Some(id),
                None => return,
            }
        }
    }

    /// 30 threads in `flaky-tests`, the longest listed channel: more than a phone shows.
    fn long_channel(fake: &crate::fixtures::Fake) {
        serve_threads(fake, "flaky-tests", 30);
    }

    /// The open channel's place and how many threads it holds.
    fn open_channel(rt: &mut Rt) -> (Option<String>, usize) {
        read(rt, |st| {
            st.screens
                .iter()
                .find_map(|(_, s)| match s {
                    Screen::Channel(c) => Some((slug(c.place.clone()), c.rows.len())),
                    _ => None,
                })
                .unwrap_or_default()
        })
    }

    /// With `scrolling`, the app waits for Home, opens the longest channel, and once its threads
    /// are read and laid out starts its trips, turning round each time. The line comes with the
    /// first trip, not before.
    #[test]
    fn scrolling_opens_the_longest_channel_and_turns_round() {
        let (mut rt, rec) = measuring(Measure::Scrolling, long_channel);
        rt.update(|st, _| home::refresh(st));
        let start = std::time::Instant::now();
        while !matches!(step_of(&mut rt), Step::In { .. }) {
            assert!(
                rec.said.borrow().is_empty(),
                "said before the first trip: {:?}",
                step_of(&mut rt)
            );
            rt.frame(1.0 / 60.0);
            assert!(start.elapsed().as_secs() < 20, "never began");
        }
        assert_eq!(*rec.said.borrow(), ["measuring scrolling"]);
        until(&mut rt, |st| {
            matches!(
                st.measure.as_ref().map(|r| r.step),
                Some(Step::In { up: true, .. })
            )
        });
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))));
        assert_eq!(*rec.said.borrow(), ["measuring scrolling"], "said once");
        assert_eq!(rec.exit.get(), None);
    }

    /// `hidden` and `minimised` each ask the window once, only after Home's first read and
    /// [`SETTLE`] seconds of stillness after it, and say the line only once Rune shows the window
    /// in the state, so a script that waits for the line measures the state.
    #[test]
    fn hidden_and_minimised_ask_once_and_say_when_the_state_is_seen() {
        for state in [Measure::Hidden, Measure::Minimised] {
            let (mut rt, rec) = measuring(state, |_| ());
            // Before Home has read, nothing is asked or said.
            frames(&mut rt, 5);
            assert!(rec.asked.borrow().is_empty(), "{state:?} before the read");
            rt.update(|st, _| home::refresh(st));
            until(&mut rt, home_settled);
            until(&mut rt, |st| {
                matches!(st.measure.as_ref().unwrap().step, Step::Settling { .. })
            });
            // Not in the frame the read lands in, nor before the window has been still for SETTLE:
            // nothing is asked while the runtime's clock is short of the deadline, and the frame
            // that reaches it asks.
            let (at, clock) = read(&mut rt, |st| match st.measure.as_ref().unwrap().step {
                Step::Settling { at, .. } => (at, st.clock),
                other => panic!("not settling: {other:?}"),
            });
            assert!(
                at - clock > SETTLE - 1.0,
                "{state:?} deadline {at} from {clock}"
            );
            loop {
                rt.frame(1.0 / 60.0);
                let clock = read(&mut rt, |st| st.clock);
                if clock < at {
                    assert!(
                        rec.asked.borrow().is_empty(),
                        "{state:?} asked at {clock}, before {at}"
                    );
                } else {
                    break;
                }
            }
            assert_eq!(
                rec.asked.borrow().len(),
                1,
                "{state:?} not asked in the frame that reaches {at}"
            );
            assert_eq!(step_of(&mut rt), Step::Asked);
            frames(&mut rt, 30);
            let op = if state == Measure::Hidden {
                "hide"
            } else {
                "minimise"
            };
            assert_eq!(*rec.asked.borrow(), [op], "{state:?} asked once");
            assert!(rec.said.borrow().is_empty(), "{state:?} said before seen");
            // The window shows the state.
            match state {
                Measure::Hidden => {
                    rt.update(|st, _| visible(st, true));
                    assert!(rec.said.borrow().is_empty(), "shown is not hidden");
                    rt.update(|st, tx| crate::ui::mac::shown(st, false, tx));
                }
                _ => {
                    rec.minimised.set(true);
                    frames(&mut rt, 30);
                }
            }
            assert_eq!(*rec.said.borrow(), [format!("measuring {}", state.name())]);
            // Once said, nothing more is asked or said.
            rt.update(|st, _| visible(st, false));
            frames(&mut rt, 30);
            assert_eq!(rec.said.borrow().len(), 1, "{state:?} said once");
            assert_eq!(*rec.asked.borrow(), [op], "{state:?} asked once");
            assert_eq!(step_of(&mut rt), Step::Done);
        }
    }

    /// A frame that draws while `hidden` waits moves the ask on to [`SETTLE`] after it, so the
    /// window is not asked while that frame may be in flight; a screen that never stops drawing
    /// is asked at [`SETTLE_MAX`] after the read all the same.
    #[test]
    fn a_frame_that_draws_while_settling_moves_the_ask_on_up_to_the_longest_wait() {
        let (mut rt, rec) = measuring(Measure::Hidden, |_| ());
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, home_settled);
        let deadline = |rt: &mut Rt| {
            read(rt, |st| match st.measure.as_ref().unwrap().step {
                Step::Settling { at, .. } => Some((at, st.clock)),
                _ => None,
            })
        };
        // Run until settling, then let the clock go most of the way to the ask.
        while deadline(&mut rt).is_none() {
            rt.frame(1.0 / 60.0);
        }
        frames(&mut rt, ((SETTLE - 1.0) * 60.0) as usize);
        let (first, clock) = deadline(&mut rt).expect("still settling");
        assert!(first - clock < 1.5, "close to the ask: {first} at {clock}");
        // A frame draws: a notice that has run out is cleared, which changes the drawing.
        rt.update(|st, _| st.notice = Some((String::new(), 0.0)));
        rt.frame(1.0 / 60.0);
        let (moved, clock) = deadline(&mut rt).expect("still settling");
        assert!(moved > first + 3.0, "moved on: {first} to {moved}");
        assert!(moved - clock > SETTLE - 0.1, "{moved} from {clock}");
        assert!(rec.asked.borrow().is_empty(), "asked while drawing");
        // Drawing every frame, the ask still comes, at the longest wait after the read.
        let by = read(&mut rt, |st| match st.measure.as_ref().unwrap().step {
            Step::Settling { by, .. } => by,
            other => panic!("not settling: {other:?}"),
        });
        while rec.asked.borrow().is_empty() {
            rt.update(|st, _| st.notice = Some((String::new(), 0.0)));
            rt.frame(1.0 / 60.0);
            let clock = read(&mut rt, |st| st.clock);
            assert!(clock < by + 0.1, "never asked by {by}, at {clock}");
        }
        assert_eq!(*rec.asked.borrow(), ["hide"]);
    }

    /// `scrolling` moves the viewport of the open channel's list from its foot to its top and
    /// back, over and over: the offset follows the trips, not just the run's own bookkeeping.
    #[test]
    fn scrolling_moves_the_channel_list_from_foot_to_top_and_back() {
        let (mut rt, _) = measuring(Measure::Scrolling, long_channel);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| {
            matches!(st.measure.as_ref().map(|r| r.step), Some(Step::In { .. }))
        });
        let offset = |rt: &mut Rt| rt.scroll_offset_f64("channel-list").map(|o| o.1);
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

    /// With no list taller than its view (an empty Home, or short lists) `scrolling` does not
    /// wait and does not say it measures: it says it is unavailable and exits 3.
    #[test]
    fn scrolling_with_no_list_that_scrolls_is_unavailable() {
        let empty = |fake: &crate::fixtures::Fake| {
            let mut empty: serde_json::Value =
                serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
            empty["works"] = serde_json::json!([]);
            empty["general"]["open"] = 0.into();
            fake.serve("/api/nav", empty.to_string());
            let none = crate::fixtures::topics::page("{\"topics\":[]}", "general=1");
            fake.serve("/api/topics?general=1&state=any&order=started", none);
        };
        // An empty Home, and a Home whose two channels (General and one piece of work) each hold a few threads.
        for (name, serve) in [
            (
                "empty",
                Box::new(empty) as Box<dyn FnOnce(&crate::fixtures::Fake)>,
            ),
            (
                "short",
                Box::new(|fake: &crate::fixtures::Fake| {
                    let mut nav: serde_json::Value =
                        serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
                    nav["works"] = nav["works"].as_array().unwrap()[..1].to_vec().into();
                    fake.serve("/api/nav", nav.to_string());
                }),
            ),
        ] {
            let (mut rt, rec) = measuring(Measure::Scrolling, serve);
            rt.update(|st, _| home::refresh(st));
            let start = std::time::Instant::now();
            while rec.exit.get().is_none() {
                rt.frame(1.0 / 60.0);
                assert!(start.elapsed().as_secs() < 20, "{name}: no answer");
            }
            assert_eq!(rec.exit.get(), Some(3), "{name}");
            assert_eq!(
                *rec.said.borrow(),
                ["measuring scrolling: unavailable, no list scrolls"],
                "{name}"
            );
            frames(&mut rt, 600);
            assert_eq!(rec.said.borrow().len(), 1, "{name}: nothing more said");
            assert_eq!(step_of(&mut rt), Step::Done);
        }
    }

    /// `--measure-state` reaches the run through the path `main` takes it: the flags parsed, the
    /// app started on them. A copy with `scrolling` opens the longest channel with no test setting
    /// the run by hand.
    #[test]
    fn the_flag_reaches_the_run_through_the_startup_path() {
        use std::sync::Arc;

        use crate::ui_tests::{device_for, runtime_args};

        let dir = std::env::temp_dir().join(format!("yard-app-measure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        rune::prefs::Prefs::at(dir.join("prefs.json"))
            .set("origin", KEPT)
            .unwrap();
        let fake = Arc::new(crate::fixtures::Fake::console());
        long_channel(&fake);
        let arg = dir.to_str().unwrap();
        let args = ["--data-dir", arg, "--measure-state", "scrolling"];
        let mut rt = runtime_args(&fake, &args, device_for(PHONE), PHONE);
        assert_eq!(
            read(&mut rt, |st| st.measure.as_ref().map(|r| r.state)),
            Some(Measure::Scrolling)
        );
        until(&mut rt, |st| {
            matches!(st.measure.as_ref().map(|r| r.step), Some(Step::In { .. }))
        });
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Channel(_))));
        // Without the flag, no run.
        let mut rt = runtime_args(&fake, &["--data-dir", arg], device_for(PHONE), PHONE);
        assert!(read(&mut rt, |st| st.measure.is_none()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A channel with fewer open threads can hold more threads (the list has closed ones too): the
    /// run does not stop at the one with the most open threads when it fits and another scrolls.
    #[test]
    fn a_list_that_fits_is_followed_by_the_next_channel_before_giving_up() {
        let serve = |fake: &crate::fixtures::Fake| {
            let mut nav: serde_json::Value =
                serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
            nav["general"]["open"] = 0.into();
            nav["works"] = nav["works"].as_array().unwrap()[..2].to_vec().into();
            // `identities` has the most open threads but two threads; `eval` has one open
            // thread among many closed ones.
            nav["works"][0]["open"] = 1.into();
            nav["works"][1]["open"] = 2.into();
            fake.serve("/api/nav", nav.to_string());
            serve_threads(fake, "identities", 2);
            serve_threads(fake, "eval", 30);
        };
        let (mut rt, rec) = measuring(Measure::Scrolling, serve);
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| {
            matches!(st.measure.as_ref().map(|r| r.step), Some(Step::In { .. }))
        });
        assert_eq!(open_channel(&mut rt).0, Some("eval".into()));
        assert_eq!(*rec.said.borrow(), ["measuring scrolling"]);
        assert_eq!(rec.exit.get(), None);
    }

    /// A channel's first page holds 30 threads: a trip to the top reads the pages older than it,
    /// and the run turns round only at the top of the whole list, not after one timer.
    #[test]
    fn a_trip_goes_up_through_every_older_page_before_turning_round() {
        let (mut rt, _) = measuring(Measure::Scrolling, |fake| {
            serve_threads(fake, "flaky-tests", 75)
        });
        rt.update(|st, _| home::refresh(st));
        until(&mut rt, |st| {
            matches!(st.measure.as_ref().map(|r| r.step), Some(Step::In { .. }))
        });
        assert_eq!(
            open_channel(&mut rt).1,
            30,
            "the newest page only, before the trip"
        );
        // The list is sent back to the foot only with every page in and the list at its top.
        let offset = |rt: &mut Rt| rt.scroll_offset_f64("channel-list").map(|o| o.1);
        let start = std::time::Instant::now();
        let mut before = offset(&mut rt);
        while !matches!(step_of(&mut rt), Step::In { up: true, .. }) {
            before = offset(&mut rt);
            rt.frame(1.0 / 60.0);
            std::thread::sleep(std::time::Duration::from_millis(5));
            assert!(start.elapsed().as_secs() < 60, "never turned round");
        }
        assert_eq!(open_channel(&mut rt).1, 75);
        assert!(
            before.is_some_and(|y| y < 1.0),
            "turned round at the top: {before:?}"
        );
    }

    #[test]
    fn the_listed_channels_are_tried_longest_first() {
        let works = vec![
            work("a", 3, false),
            work("b", 9, false),
            work("c", 20, true),
        ];
        assert_eq!(
            slug(by_length(&nav(5, works.clone()))[0].clone()),
            Some("b".into())
        );
        assert_eq!(
            slug(by_length(&nav(12, vec![work("a", 3, false)]))[0].clone()),
            None
        );
        // Every listed channel, the one with the most open threads first, General before a tie.
        let order: Vec<_> = by_length(&nav(5, works)).into_iter().map(slug).collect();
        assert_eq!(order, [Some("b".into()), None, Some("a".into())]);
    }
}
