//! Automated scroll measurement: count complete channel lists before choosing the longest.
//! Durations are between Rune submission callbacks, not display scanout.

use std::time::{Duration, Instant};

use rune::{ScrollGlide, Spring, Tx};

use super::{Screen, State, channel, home, measure, thread};

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Start,
    Scan,
    OpenChannel,
    LoadChannel,
    PositionChannel,
    CaptureChannel,
    OpenThreadPlace,
    OpenThread,
    LoadThread,
    PositionThread,
    CaptureThread,
    Done,
}

fn emit(figures: Vec<(String, f64)>) {
    #[cfg(target_os = "macos")]
    super::app_measure::emit(figures);
    #[cfg(not(target_os = "macos"))]
    let _ = figures;
}

fn reason_line(label: &str, reason: &str) -> String {
    format!("yard-app-scroll-unmeasured {label}: {reason}")
}

fn unmeasured(label: &str, reason: &str) {
    let line = reason_line(label, reason);
    eprintln!("{line}");
    #[cfg(test)]
    REASONS.with(|lines| lines.borrow_mut().push(line));
}

#[cfg(test)]
thread_local! {
    static REASONS: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct Capture {
    label: &'static str,
    pos: f32,
    previous_pos: f32,
    previous: Option<Instant>,
    intervals: Vec<f64>,
    moved: bool,
    done: bool,
}

impl Capture {
    fn new(label: &'static str, pos: f32) -> Self {
        Self {
            label,
            pos,
            previous_pos: pos,
            previous: None,
            intervals: Vec::new(),
            moved: false,
            done: false,
        }
    }

    fn drawn(&mut self, at: Instant) {
        if self.done {
            return;
        }
        if (self.pos - self.previous_pos).abs() > 0.5 {
            self.moved = true;
        }
        if let Some(prev) = self.previous {
            self.intervals
                .push(at.saturating_duration_since(prev).as_secs_f64() * 1000.0);
        }
        self.previous = Some(at);
        self.previous_pos = self.pos;
    }

    fn failure(&self, timed_out: bool) -> Option<&'static str> {
        if timed_out && !self.done {
            Some(if self.moved {
                "capture timed out before reaching the top"
            } else {
                "capture timed out without movement"
            })
        } else if self.done && !self.moved {
            Some("capture saw no movement")
        } else if self.done && self.intervals.len() < 2 {
            Some("capture had fewer than two frame intervals")
        } else {
            None
        }
    }

    // The position read on the next poll belongs to the last submitted frame.
    fn position(&mut self, pos: f32) -> Vec<(String, f64)> {
        self.pos = pos;
        if self.done || pos > 1.0 {
            return Vec::new();
        }
        self.moved |= (pos - self.previous_pos).abs() > 0.5;
        self.done = true;
        if !self.moved || self.intervals.len() < 2 {
            return Vec::new();
        }
        let mut sorted = self.intervals.clone();
        sorted.sort_by(f64::total_cmp);
        let n = sorted.len();
        let median = if n.is_multiple_of(2) {
            (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
        } else {
            sorted[n / 2]
        };
        let p95 = sorted[(n * 95).div_ceil(100) - 1];
        let over = sorted.iter().filter(|v| **v > 16.7).count() as f64;
        [
            ("median_ms", median),
            ("p95_ms", p95),
            ("slowest_ms", sorted[n - 1]),
            ("over_16_7", over),
        ]
        .into_iter()
        .map(|(name, value)| (format!("{}.scroll.{name}", self.label), value))
        .collect()
    }
}

pub(super) struct Run {
    stage: Stage,
    since: Instant,
    places: Vec<channel::Place>,
    index: usize,
    best: Option<(usize, channel::Place)>,
    long_thread: Option<(u32, u64, String, channel::Place)>,
    incomplete: bool,
    capture: Option<Capture>,
}

impl Run {
    pub(super) fn new() -> Self {
        Self {
            stage: Stage::Start,
            since: Instant::now(),
            places: Vec::new(),
            index: 0,
            best: None,
            long_thread: None,
            incomplete: false,
            capture: None,
        }
    }

    fn set(&mut self, stage: Stage) {
        self.stage = stage;
        self.since = Instant::now();
    }
    fn timed_out(&self) -> bool {
        self.since.elapsed() > Duration::from_secs(20)
    }

    pub(super) fn drawn(&mut self, now: Instant) -> Vec<(String, f64)> {
        if let Some(capture) = &mut self.capture {
            capture.drawn(now);
        }
        Vec::new()
    }

    pub(super) fn step(&mut self, st: &mut State, now: f64, tx: &mut Tx) -> bool {
        if self.stage == Stage::Done {
            return false;
        }
        tx.wake_at(
            now + if self.capture.is_some() {
                1.0 / 60.0
            } else {
                0.1
            },
        );
        match self.stage {
            Stage::Start => {
                let Some(nav) = home::nav_now(st) else {
                    if self.timed_out() {
                        unmeasured("channel", "Home navigation timed out");
                        unmeasured("thread", "Home navigation timed out");
                        self.finish(st);
                    }
                    return false;
                };
                self.places = measure::by_length(nav);
                self.index = 0;
                self.start_scan(st)
            }
            Stage::Scan => {
                if self.timed_out() {
                    self.incomplete = true;
                    return self.next_scan(st);
                }
                let Some((_, more)) = channel::list_reach(st) else {
                    return false;
                };
                if more {
                    channel::top_shown(st);
                    return false;
                }
                let place = &self.places[self.index];
                let current = st.open_conversations().find_map(|screen| match screen {
                    Screen::Channel(c)
                        if c.place == *place && matches!(c.read, channel::Read::Ready) =>
                    {
                        Some(c)
                    }
                    _ => None,
                });
                let Some(c) = current else { return false };
                if self.best.as_ref().is_none_or(|(n, _)| c.rows.len() > *n) {
                    self.best = Some((c.rows.len(), place.clone()));
                }
                if let Some(row) = c
                    .rows
                    .iter()
                    .max_by_key(|r| r.replies)
                    .filter(|r| r.replies >= 10)
                    && self
                        .long_thread
                        .as_ref()
                        .is_none_or(|(n, ..)| row.replies > *n)
                {
                    self.long_thread =
                        Some((row.replies, row.id, row.title.clone(), place.clone()));
                }
                self.next_scan(st)
            }
            Stage::OpenChannel => {
                if self.incomplete || self.best.as_ref().is_none_or(|(n, _)| *n == 0) {
                    unmeasured(
                        "channel",
                        if self.incomplete {
                            "channel scan timed out"
                        } else {
                            "no channel rows"
                        },
                    );
                    self.set(Stage::OpenThreadPlace);
                    return false;
                }
                home::go_home(st);
                channel::open(st, self.best.as_ref().unwrap().1.clone());
                self.set(Stage::LoadChannel);
                true
            }
            Stage::LoadChannel => {
                if self.timed_out() {
                    unmeasured("channel", "loading channel timed out");
                    self.set(Stage::OpenThreadPlace);
                    return false;
                }
                let Some(([_, max], more)) = channel::list_reach(st) else {
                    return false;
                };
                if more {
                    channel::top_shown(st);
                    return false;
                }
                if max <= 1.0 {
                    unmeasured("channel", "channel list is too short to scroll");
                    self.set(Stage::OpenThreadPlace);
                    return false;
                }
                tx.scroll_to_instant("channel-list", 0.0, 1.0e9);
                self.set(Stage::PositionChannel);
                true
            }
            Stage::PositionChannel => {
                if self.timed_out() {
                    unmeasured("channel", "positioning channel timed out");
                    self.set(Stage::OpenThreadPlace);
                    return false;
                }
                let Some(([pos, max], _)) = channel::list_reach(st) else {
                    return false;
                };
                if pos < max - 1.0 {
                    return false;
                }
                self.capture = Some(Capture::new("channel", pos));
                glide(tx, "channel-list");
                self.set(Stage::CaptureChannel);
                true
            }
            Stage::CaptureChannel => {
                let pos = channel::list_reach(st).map(|(p, _)| p[0]);
                if let (Some(c), Some(pos)) = (&mut self.capture, pos) {
                    emit(c.position(pos));
                }
                if self.capture.as_ref().is_some_and(|c| c.done) || self.timed_out() {
                    if let Some(reason) = self
                        .capture
                        .as_ref()
                        .and_then(|c| c.failure(self.timed_out()))
                    {
                        unmeasured("channel", reason);
                    }
                    self.capture = None;
                    self.set(Stage::OpenThreadPlace);
                }
                false
            }
            Stage::OpenThreadPlace => {
                let Some((_, _, _, place)) = self.long_thread.clone().filter(|_| !self.incomplete)
                else {
                    unmeasured(
                        "thread",
                        if self.incomplete {
                            "channel scan timed out"
                        } else {
                            "no thread with at least 10 replies"
                        },
                    );
                    self.finish(st);
                    return false;
                };
                home::go_home(st);
                channel::open(st, place);
                self.set(Stage::OpenThread);
                true
            }
            Stage::OpenThread => {
                if self.timed_out() {
                    unmeasured("thread", "opening thread channel timed out");
                    self.finish(st);
                    return false;
                }
                if channel::list_reach(st).is_none() {
                    return false;
                }
                let Some((_, id, title, _)) = self.long_thread.clone() else {
                    unmeasured("thread", "selected thread is unavailable");
                    self.finish(st);
                    return false;
                };
                let Some(origin) = home::origin(st) else {
                    unmeasured("thread", "console origin is unavailable");
                    self.finish(st);
                    return false;
                };
                if matches!(st.conversation_top(), Screen::Thread(_)) {
                    super::places::close_thread(st);
                }
                thread::open(st, origin, id, title);
                self.set(Stage::LoadThread);
                true
            }
            Stage::LoadThread => {
                if self.timed_out() {
                    unmeasured("thread", "loading thread timed out");
                    self.finish(st);
                    return false;
                }
                let Some(pos) = thread::measure_position(st) else {
                    return false;
                };
                if thread::measure_reveal_all(st) {
                    // Wait for the full post window to be laid out before positioning it.
                    return true;
                }
                if pos.max[1] <= 1.0 {
                    unmeasured("thread", "thread is too short to scroll");
                    self.finish(st);
                    return false;
                }
                tx.scroll_to_instant("thread-posts", 0.0, 1.0e9);
                self.set(Stage::PositionThread);
                true
            }
            Stage::PositionThread => {
                if self.timed_out() {
                    unmeasured("thread", "positioning thread timed out");
                    self.finish(st);
                    return false;
                }
                let Some(pos) = thread::measure_position(st) else {
                    return false;
                };
                if pos.offset[1] < pos.max[1] - 1.0 {
                    return false;
                }
                self.capture = Some(Capture::new("thread", pos.offset[1]));
                glide(tx, "thread-posts");
                self.set(Stage::CaptureThread);
                true
            }
            Stage::CaptureThread => {
                let pos = thread::measure_position(st).map(|p| p.offset[1]);
                if let (Some(c), Some(pos)) = (&mut self.capture, pos) {
                    emit(c.position(pos));
                }
                if self.capture.as_ref().is_some_and(|c| c.done) || self.timed_out() {
                    if let Some(reason) = self
                        .capture
                        .as_ref()
                        .and_then(|c| c.failure(self.timed_out()))
                    {
                        unmeasured("thread", reason);
                    }
                    self.capture = None;
                    self.finish(st);
                }
                false
            }
            Stage::Done => false,
        }
    }

    fn start_scan(&mut self, st: &mut State) -> bool {
        if self.index >= self.places.len() {
            self.set(Stage::OpenChannel);
            return false;
        }
        home::go_home(st);
        channel::open(st, self.places[self.index].clone());
        self.set(Stage::Scan);
        true
    }
    fn next_scan(&mut self, st: &mut State) -> bool {
        self.index += 1;
        self.start_scan(st)
    }
    fn finish(&mut self, st: &mut State) {
        home::go_home(st);
        self.set(Stage::Done);
        eprintln!("yard-app-measure-finished");
    }
}

fn glide(tx: &mut Tx, key: &'static str) {
    tx.scroll_to_glide(
        key,
        0.0,
        0.0,
        ScrollGlide::new()
            .spring(Spring::new(4.0, 0.0))
            .pre_jump(false),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn long_thread_reaches_the_true_top_and_completes_capture() {
        use crate::ui_tests::{MAC, has};
        use std::sync::Arc;

        let fake = Arc::new(crate::fixtures::Fake::console());
        let posts: Vec<_> = (1..=250)
            .map(|id| {
                serde_json::json!({
                    "id": id, "at": 1_796_209_800_000_i64 + id * 60_000,
                    "sender": "surveyor", "kind": "reply", "text": format!("Post {id}")
                })
            })
            .collect();
        fake.serve(
            "/api/topics/500",
            serde_json::json!({
                "id": 500, "title": "A long thread", "state": "open",
                "members": ["surveyor"], "posts": posts
            })
            .to_string(),
        );
        let mut rt = thread::tests::opened(&fake, MAC, 500);
        assert!(!has(&rt, "post-1"));
        let mut run = Run::new();
        run.set(Stage::LoadThread);
        let started = Instant::now();
        let mut captured = false;
        for frame in 0..1200 {
            rt.update(|st, tx| {
                run.step(st, frame as f64 / 60.0, tx);
            });
            rt.frame(1.0 / 60.0);
            if run.stage == Stage::CaptureThread {
                captured = true;
                assert!(
                    has(&rt, "post-1"),
                    "the oldest posts must be laid out before capture"
                );
                run.drawn(started + Duration::from_millis(frame * 17));
            }
            if run.stage == Stage::Done {
                break;
            }
        }
        assert!(captured, "thread scroll never started");
        assert!(
            run.stage == Stage::Done,
            "thread scroll never reached its true top"
        );
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "scroll timed out"
        );
    }

    #[test]
    fn aborted_stages_report_the_reason_for_each_scroll() {
        use crate::ui_tests::{MAC, kept, runtime};
        use std::sync::Arc;

        let fake = Arc::new(crate::fixtures::Fake::console());
        let mut rt = runtime(&fake, kept("http://console.test"), MAC);
        for (stage, expected) in [
            (
                Stage::OpenChannel,
                "yard-app-scroll-unmeasured channel: no channel rows",
            ),
            (
                Stage::LoadChannel,
                "yard-app-scroll-unmeasured channel: loading channel timed out",
            ),
            (
                Stage::PositionChannel,
                "yard-app-scroll-unmeasured channel: positioning channel timed out",
            ),
            (
                Stage::OpenThreadPlace,
                "yard-app-scroll-unmeasured thread: no thread with at least 10 replies",
            ),
            (
                Stage::OpenThread,
                "yard-app-scroll-unmeasured thread: opening thread channel timed out",
            ),
            (
                Stage::LoadThread,
                "yard-app-scroll-unmeasured thread: loading thread timed out",
            ),
            (
                Stage::PositionThread,
                "yard-app-scroll-unmeasured thread: positioning thread timed out",
            ),
        ] {
            let mut run = Run::new();
            run.stage = stage;
            run.since = Instant::now() - Duration::from_secs(21);
            REASONS.with(|lines| lines.borrow_mut().clear());
            rt.update(|st, tx| {
                run.step(st, 0.0, tx);
            });
            REASONS.with(|lines| assert_eq!(&*lines.borrow(), &[expected]));
        }
        for (stage, expected) in [
            (
                Stage::OpenChannel,
                "yard-app-scroll-unmeasured channel: channel scan timed out",
            ),
            (
                Stage::OpenThreadPlace,
                "yard-app-scroll-unmeasured thread: channel scan timed out",
            ),
        ] {
            let mut run = Run::new();
            run.stage = stage;
            run.incomplete = true;
            REASONS.with(|lines| lines.borrow_mut().clear());
            rt.update(|st, tx| {
                run.step(st, 0.0, tx);
            });
            REASONS.with(|lines| assert_eq!(&*lines.borrow(), &[expected]));
        }
    }

    #[test]
    fn home_navigation_timeout_reports_both_scrolls() {
        use crate::ui_tests::{MAC, runtime};
        use std::sync::Arc;

        let fake = Arc::new(crate::fixtures::Fake::console());
        let mut rt = runtime(&fake, rune::prefs::Prefs::memory(), MAC);
        let mut run = Run::new();
        run.since = Instant::now() - Duration::from_secs(21);
        REASONS.with(|lines| lines.borrow_mut().clear());
        rt.update(|st, tx| {
            assert!(home::nav_now(st).is_none());
            run.step(st, 0.0, tx);
        });
        REASONS.with(|lines| {
            assert_eq!(
                &*lines.borrow(),
                &[
                    "yard-app-scroll-unmeasured channel: Home navigation timed out",
                    "yard-app-scroll-unmeasured thread: Home navigation timed out",
                ]
            )
        });
        assert!(run.stage == Stage::Done);
    }

    #[test]
    fn opening_thread_reports_unavailable_thread_or_origin() {
        use crate::ui_tests::MAC;
        use std::sync::Arc;

        let fake = Arc::new(crate::fixtures::Fake::console());
        for missing_origin in [false, true] {
            let mut rt = channel::tests::opened(&fake, MAC, "channel-general");
            let mut run = Run::new();
            run.stage = Stage::OpenThread;
            if missing_origin {
                run.long_thread = Some((
                    10,
                    500,
                    "Thread".into(),
                    channel::Place::Role("surveyor".into()),
                ));
            }
            REASONS.with(|lines| lines.borrow_mut().clear());
            rt.update(|st, tx| {
                assert!(channel::list_reach(st).is_some());
                // Keep the stack intact while simulating a Home that disappeared.
                let home = missing_origin.then(|| {
                    let (_, screen) = st
                        .screens
                        .iter_mut()
                        .find(|(_, s)| matches!(s, Screen::Home(_)))
                        .unwrap();
                    std::mem::replace(
                        screen,
                        Screen::Stub(crate::ui::stub::Stub::new("Unavailable")),
                    )
                });
                run.step(st, 0.0, tx);
                if let Some(home) = home {
                    let (_, screen) = st
                        .screens
                        .iter_mut()
                        .find(|(_, s)| matches!(s, Screen::Stub(_)))
                        .unwrap();
                    *screen = home;
                }
            });
            let expected = if missing_origin {
                "yard-app-scroll-unmeasured thread: console origin is unavailable"
            } else {
                "yard-app-scroll-unmeasured thread: selected thread is unavailable"
            };
            REASONS.with(|lines| assert_eq!(&*lines.borrow(), &[expected]));
            assert!(run.stage == Stage::Done);
        }
    }

    #[test]
    fn capture_stages_emit_failure_reasons() {
        use crate::ui_tests::{MAC, runtime};
        use std::sync::Arc;

        let fake = Arc::new(crate::fixtures::Fake::console());
        let mut rt = runtime(&fake, rune::prefs::Prefs::memory(), MAC);
        for (stage, label) in [
            (Stage::CaptureChannel, "channel"),
            (Stage::CaptureThread, "thread"),
        ] {
            for timed_out in [false, true] {
                let mut run = Run::new();
                run.stage = stage;
                let mut capture = Capture::new(label, 0.0);
                capture.done = !timed_out;
                run.capture = Some(capture);
                if timed_out {
                    run.since = Instant::now() - Duration::from_secs(21);
                }
                REASONS.with(|lines| lines.borrow_mut().clear());
                rt.update(|st, tx| {
                    run.step(st, 0.0, tx);
                });
                let expected = match (label, timed_out) {
                    ("channel", false) => {
                        "yard-app-scroll-unmeasured channel: capture saw no movement"
                    }
                    ("channel", true) => {
                        "yard-app-scroll-unmeasured channel: capture timed out without movement"
                    }
                    ("thread", false) => {
                        "yard-app-scroll-unmeasured thread: capture saw no movement"
                    }
                    ("thread", true) => {
                        "yard-app-scroll-unmeasured thread: capture timed out without movement"
                    }
                    _ => unreachable!(),
                };
                REASONS.with(|lines| assert_eq!(&*lines.borrow(), &[expected]));
            }
        }
    }

    #[test]
    fn scan_timeout_explains_both_missing_scrolls() {
        use crate::ui_tests::{MAC, kept, runtime};
        use std::sync::Arc;
        let fake = Arc::new(crate::fixtures::Fake::console());
        let mut rt = runtime(&fake, kept("http://console.test"), MAC);
        let mut run = Run::new();
        run.places.push(channel::Place::Role("surveyor".into()));
        run.stage = Stage::Scan;
        run.since = Instant::now() - Duration::from_secs(21);
        REASONS.with(|lines| lines.borrow_mut().clear());
        rt.update(|st, tx| {
            run.step(st, 0.0, tx);
        });
        rt.update(|st, tx| {
            run.step(st, 0.0, tx);
        });
        rt.update(|st, tx| {
            run.step(st, 0.0, tx);
        });
        REASONS.with(|lines| {
            assert_eq!(
                &*lines.borrow(),
                &[
                    "yard-app-scroll-unmeasured channel: channel scan timed out",
                    "yard-app-scroll-unmeasured thread: channel scan timed out",
                ]
            )
        });
    }

    #[test]
    fn short_lists_report_why_they_cannot_scroll() {
        use std::sync::Arc;
        let fake = Arc::new(crate::fixtures::Fake::console());
        fake.serve("/api/topics/500", serde_json::json!({
            "id": 500, "title": "Short", "state": "open", "members": ["surveyor"],
            "posts": [{"id": 1, "at": 1796209800000_i64, "sender": "surveyor", "kind": "reply", "text": "Short"}]
        }).to_string());
        let mut rt = thread::tests::opened(&fake, (2000.0, 4000.0), 500);
        let mut run = Run::new();
        run.stage = Stage::LoadThread;
        REASONS.with(|lines| lines.borrow_mut().clear());
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
            rt.update(|st, tx| {
                run.step(st, 0.0, tx);
            });
            if run.stage == Stage::Done {
                break;
            }
        }
        REASONS.with(|lines| {
            assert_eq!(
                &*lines.borrow(),
                &["yard-app-scroll-unmeasured thread: thread is too short to scroll"]
            )
        });

        let mut rt = channel::tests::opened(&fake, (2000.0, 4000.0), "channel-general");
        let mut run = Run::new();
        run.stage = Stage::LoadChannel;
        REASONS.with(|lines| lines.borrow_mut().clear());
        for _ in 0..10 {
            rt.frame(1.0 / 60.0);
            rt.update(|st, tx| {
                run.step(st, 0.0, tx);
            });
            if run.stage == Stage::OpenThreadPlace {
                break;
            }
        }
        REASONS.with(|lines| {
            assert_eq!(
                &*lines.borrow(),
                &["yard-app-scroll-unmeasured channel: channel list is too short to scroll"]
            )
        });
    }

    #[test]
    fn capture_failures_explain_missing_figures() {
        for label in ["channel", "thread"] {
            let mut c = Capture::new(label, 100.0);
            assert_eq!(
                reason_line(label, c.failure(true).unwrap()),
                format!("yard-app-scroll-unmeasured {label}: capture timed out without movement")
            );
            c.moved = true;
            assert_eq!(
                reason_line(label, c.failure(true).unwrap()),
                format!(
                    "yard-app-scroll-unmeasured {label}: capture timed out before reaching the top"
                )
            );
            let mut c = Capture::new(label, 0.0);
            assert!(c.position(0.0).is_empty());
            assert_eq!(
                reason_line(label, c.failure(false).unwrap()),
                format!("yard-app-scroll-unmeasured {label}: capture saw no movement")
            );
            let mut c = Capture::new(label, 100.0);
            assert!(c.position(0.0).is_empty());
            assert_eq!(
                reason_line(label, c.failure(false).unwrap()),
                format!(
                    "yard-app-scroll-unmeasured {label}: capture had fewer than two frame intervals"
                )
            );
        }
    }

    #[test]
    fn reports_only_a_completed_moving_scroll() {
        let now = Instant::now();
        for label in ["channel", "thread"] {
            let mut c = Capture::new(label, 100.0);
            c.drawn(now);
            assert!(c.position(50.0).is_empty());
            c.drawn(now + Duration::from_millis(10));
            assert!(c.position(10.0).is_empty());
            c.drawn(now + Duration::from_millis(30));
            // Poll observes the last frame reached the top; no later callback is needed.
            let got = c.position(0.0);
            assert_eq!(
                got,
                [
                    (format!("{label}.scroll.median_ms"), 15.0),
                    (format!("{label}.scroll.p95_ms"), 20.0),
                    (format!("{label}.scroll.slowest_ms"), 20.0),
                    (format!("{label}.scroll.over_16_7"), 1.0)
                ]
            );
            c.drawn(now + Duration::from_secs(10));
            assert!(c.position(0.0).is_empty());
        }
        let mut still = Capture::new("thread", 100.0);
        still.drawn(now);
        still.drawn(now + Duration::from_millis(20));
        assert!(still.position(100.0).is_empty());
    }
}
