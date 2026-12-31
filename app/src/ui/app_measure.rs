//! Opt-in ordinary-app submission timing. Rune's drawn callback is not physical scanout.

use std::time::{Duration, Instant, SystemTime};

use rune::Tx;

use super::{Screen, State, channel, home, measure, system, thread};

const OPENINGS: [(&str, &str); 10] = [
    ("channel", "first"),
    ("home", "first"),
    ("channel", "again"),
    ("thread", "first"),
    ("thread", "again"),
    ("direct", "first"),
    ("direct", "again"),
    ("system", "first"),
    ("system", "again"),
    ("home", "again"),
];

struct Opening {
    label: String,
    started: Instant,
    first: Option<f64>,
    ready: bool,
    done: bool,
}

pub(super) struct Timing {
    start: Option<SystemTime>,
    first: bool,
    home_ready: bool,
    home_drawn: bool,
    drive: bool,
    frames: u64,
    stage: usize,
    prepared: Option<(u64, Instant)>,
    active: Option<Opening>,
    channel: Option<channel::Place>,
    role: Option<String>,
    selected_thread: Option<(u64, String)>,
    scroll: super::app_scroll_measure::Run,
}

impl Timing {
    pub(super) fn new(start: Option<SystemTime>, drive: bool) -> Self {
        Self {
            start,
            first: false,
            home_ready: false,
            home_drawn: false,
            drive,
            frames: 0,
            stage: 0,
            prepared: None,
            active: None,
            channel: None,
            role: None,
            selected_thread: None,
            scroll: super::app_scroll_measure::Run::new(),
        }
    }

    pub(super) fn home_ready(&mut self) {
        self.home_ready = true;
    }

    /// Only a callback, never a poll or read completion, supplies a figure.
    fn drawn_at(&mut self, wall: SystemTime, clock: Instant) -> Vec<(String, f64)> {
        self.frames += 1;
        let mut out = Vec::new();
        let elapsed = self
            .start
            .and_then(|start| wall.duration_since(start).ok())
            .map(|d| d.as_secs_f64() * 1000.0);
        if !self.first {
            self.first = true;
            if let Some(ms) = elapsed {
                out.push(("startup.first_frame".into(), ms));
            }
        }
        if self.home_ready && !self.home_drawn {
            self.home_drawn = true;
            if let Some(ms) = elapsed {
                out.push(("startup.home_content".into(), ms));
            }
        }
        if let Some(opening) = &mut self.active {
            let ms = clock
                .saturating_duration_since(opening.started)
                .as_secs_f64()
                * 1000.0;
            let first = *opening.first.get_or_insert(ms);
            // With no data, even the first-frame figure is left unmeasured.
            if opening.ready && !opening.done {
                out.push((format!("{}.first_frame", opening.label), first));
                out.push((format!("{}.content", opening.label), ms));
                opening.done = true;
            }
        }
        out.extend(self.scroll.drawn(clock));
        out
    }

    pub(super) fn drawn(&mut self) {
        emit(self.drawn_at(SystemTime::now(), Instant::now()));
    }
}

pub(super) fn emit(figures: Vec<(String, f64)>) {
    for (figure, value) in figures {
        eprintln!(
            "yard-app-measure {}",
            serde_json::json!({"figure": figure, "value": value, "signal": "frame_drawn"})
        );
    }
}

/// Advance only after drawn callbacks. Each opening is separated from preparation by a frame.
pub(super) fn step(st: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(shared) = st.app_measure.clone() else {
        return false;
    };
    let mut m = shared.borrow_mut();
    if !m.drive || !m.home_drawn {
        return false;
    }
    if m.stage >= OPENINGS.len() {
        return m.scroll.step(st, now, tx);
    }
    tx.wake_at(now + 0.1);
    if m.channel.is_none() {
        let Some(nav) = home::nav_now(st) else {
            return false;
        };
        m.channel = measure::by_length(nav).into_iter().next();
        m.role = nav
            .direct
            .iter()
            .find(|r| r.last_at.is_some())
            .map(|r| r.role.clone());
    }
    let (screen, visit) = OPENINGS[m.stage];
    if m.active.is_some() {
        let ready = screen_ready(st, &mut m, screen);
        let opening = m.active.as_mut().unwrap();
        let newly_ready = ready && !opening.ready;
        opening.ready |= ready;
        if opening.done || opening.started.elapsed() > Duration::from_secs(15) {
            m.active = None;
            m.prepared = None;
            m.stage += 1;
        }
        return newly_ready;
    }
    if m.prepared.is_none() {
        // Home must be opened from the preceding place, not from an already open Home.
        if screen != "home" {
            home::go_home(st);
            if screen == "thread"
                && let Some(place) = m.channel.clone()
            {
                channel::open(st, place);
            }
        }
        m.prepared = Some((m.frames, Instant::now()));
        return true;
    }
    let (frame, prepared_at) = m.prepared.unwrap();
    if frame == m.frames && prepared_at.elapsed() < Duration::from_secs(15) {
        return false;
    }
    if frame == m.frames {
        m.stage += 1;
        m.prepared = None;
        return false;
    }
    let started = Instant::now();
    let possible = match screen {
        "home" => {
            home::go_home(st);
            true
        }
        "channel" => m.channel.clone().is_some_and(|place| {
            channel::open(st, place);
            true
        }),
        "direct" => m.role.clone().is_some_and(|role| {
            channel::open(st, channel::Place::Role(role));
            true
        }),
        "thread" => match (m.selected_thread.clone(), home::origin(st)) {
            (Some((id, title)), Some(origin)) => {
                if matches!(st.conversation_top(), Screen::Thread(_)) {
                    super::places::close_thread(st);
                }
                thread::open(st, origin, id, title);
                true
            }
            _ => false,
        },
        "system" => {
            system::open(st);
            true
        }
        _ => false,
    };
    m.prepared = None;
    if possible {
        let ready = screen_ready(st, &mut m, screen);
        m.active = Some(Opening {
            label: format!("{screen}.{visit}"),
            started,
            first: None,
            ready,
            done: false,
        });
    } else {
        m.stage += 1;
    }
    true
}

fn screen_ready(st: &State, m: &mut Timing, screen: &str) -> bool {
    match screen {
        "home" => matches!(st.top(), Screen::Home(_)) && home::nav_now(st).is_some(),
        "channel" | "direct" => {
            let expected = if screen == "channel" { m.channel.clone() }
                else { m.role.clone().map(channel::Place::Role) };
            st.open_conversations().find_map(|s| match s {
                Screen::Channel(c) if Some(&c.place) == expected.as_ref() && matches!(c.read, channel::Read::Ready) => {
                    if screen == "channel" && let Some(row) = c.rows.iter().max_by_key(|r| r.replies).filter(|r| r.replies >= 10) {
                        m.selected_thread = Some((row.id, row.title.clone()));
                    }
                    Some(if screen == "direct" { !c.messages.is_empty() } else { !c.rows.is_empty() })
                }
                _ => None,
            }).unwrap_or(false)
        },
        "thread" => st.open_conversations().any(|s| matches!(s, Screen::Thread(t) if Some(t.id) == m.selected_thread.as_ref().map(|t| t.0) && matches!(t.read, thread::Read::Ready(_)))),
        "system" => st.open().any(|s| matches!(s, Screen::System(s) if matches!(s.read, system::Read::Ready(_)))),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn fixture_navigation_produces_drawn_opening_figures() {
        use crate::ui_tests::{KEPT, MAC, kept, runtime};
        use std::{cell::RefCell, rc::Rc, sync::Arc};

        let fake = Arc::new(crate::fixtures::Fake::console());
        let mut rt = runtime(&fake, kept(KEPT), MAC);
        let timing = Rc::new(RefCell::new(Timing::new(Some(SystemTime::now()), true)));
        rt.update(|st, _| {
            st.app_measure = Some(Rc::clone(&timing));
            home::refresh(st);
        });
        let started = Instant::now();
        let mut figures = Vec::new();
        while !figures.iter().any(|name| name == "home.first.content") {
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "navigation never completed: {figures:?}"
            );
            rt.frame(1.0 / 60.0);
            let first_home_frame =
                timing.borrow().active.as_ref().is_some_and(|opening| {
                    opening.label == "home.first" && opening.first.is_none()
                });
            let drawn = timing
                .borrow_mut()
                .drawn_at(SystemTime::now(), Instant::now());
            if first_home_frame {
                assert!(
                    drawn.iter().any(|(name, _)| name == "home.first.content"),
                    "already-loaded Home must report content on its first frame"
                );
            }
            figures.extend(drawn.into_iter().map(|(name, _)| name));
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            figures
                .iter()
                .any(|name| name == "channel.first.first_frame")
        );
        assert!(figures.iter().any(|name| name == "channel.first.content"));
        assert!(figures.iter().any(|name| name == "home.first.first_frame"));
    }

    #[test]
    fn only_drawn_frames_after_home_is_ready_report_content() {
        let start = UNIX_EPOCH + Duration::from_secs(100);
        let clock = Instant::now();
        let mut timing = Timing::new(Some(start), false);
        assert_eq!(
            timing.drawn_at(start + Duration::from_millis(12), clock),
            [("startup.first_frame".into(), 12.0)]
        );
        assert!(
            timing
                .drawn_at(start + Duration::from_millis(15), clock)
                .is_empty()
        );
        timing.home_ready();
        assert_eq!(
            timing.drawn_at(start + Duration::from_millis(20), clock),
            [("startup.home_content".into(), 20.0)]
        );
        assert!(
            timing
                .drawn_at(start + Duration::from_millis(30), clock)
                .is_empty()
        );
        let mut missing = Timing::new(None, false);
        missing.home_ready();
        assert!(missing.drawn_at(start, clock).is_empty());
    }
}
