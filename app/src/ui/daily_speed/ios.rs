//! iOS frame observations: retain what a view showed, and count it only once Rune confirms that
//! frame was drawn. The observation hook has no access to app state and never wakes the app.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Instant, SystemTime};

use super::*;
use rune::ScrollPos;

#[derive(Clone)]
enum Position {
    Home(Rc<Cell<f32>>),
    Channel(Rc<Cell<Option<[f32; 2]>>>),
    Thread(Rc<Cell<(ScrollPos, u64)>>, u64),
    None,
}

impl Position {
    fn of(st: &State) -> Self {
        match st.top() {
            Screen::Home(h) => Self::Home(h.pull.clone()),
            Screen::Channel(c) => Self::Channel(c.reach.clone()),
            Screen::Thread(_) => match st.conversation_top() {
                Screen::Thread(t) if matches!(t.read, thread::Read::Ready(_)) => {
                    Self::Thread(t.scroll.clone(), thread::speed_drawn(t))
                }
                _ => Self::None,
            },
            _ => Self::None,
        }
    }

    fn get(&self) -> Option<f32> {
        match self {
            Self::Home(p) => Some(p.get()),
            Self::Channel(p) => p.get().map(|[y, _]| y),
            Self::Thread(p, expected) => {
                let (pos, laid) = p.get();
                (laid != 0 && laid == *expected).then_some(pos.offset[1])
            }
            Self::None => None,
        }
    }
}

#[derive(Clone)]
struct View {
    place: Place,
    ready: bool,
    signin: bool,
    hidden: bool,
    position: Position,
    now: fn() -> i64,
    zone: crate::profile::Zone,
}

struct Drawn {
    view: View,
    position: Option<f32>,
    began: Instant,
    wall: SystemTime,
    clock: Instant,
    day: String,
}

#[derive(Default)]
pub(in crate::ui) struct Frames {
    view: Option<View>,
    pending: Vec<Drawn>,
    began: Option<Instant>,
    pub(super) ready: bool,
}

impl Frames {
    /// Consume Rune's observation without touching the app handle or requesting another frame.
    #[cfg_attr(not(target_os = "ios"), allow(dead_code))]
    pub(in crate::ui) fn observe(&mut self, event: rune::FrameObservation<'_>) {
        match event {
            rune::FrameObservation::Stage(stage)
                if stage.stage() == rune::FrameStage::Redraw
                    && stage.boundary() == rune::StageBoundary::Begin =>
            {
                self.begin(Instant::now());
            }
            rune::FrameObservation::Encoded(frame)
                if frame.outcome() == rune::FrameOutcome::Drawn =>
            {
                self.confirmed(SystemTime::now(), Instant::now());
            }
            _ => {}
        }
    }

    pub(super) fn begin(&mut self, clock: Instant) {
        self.began = Some(clock);
    }

    /// Called by Rune on the UI thread only for a confirmed drawn frame. The first frame is
    /// accounted by on_ready, which follows its observation.
    pub(super) fn confirmed(&mut self, wall: SystemTime, clock: Instant) {
        if !self.ready {
            return;
        }
        if let (Some(view), Some(began)) = (&self.view, self.began.take()) {
            let t = (view.zone)((view.now)());
            self.pending.push(Drawn {
                view: view.clone(),
                position: view.position.get(),
                began,
                wall,
                clock,
                day: format!("{:04}-{:02}-{:02}", t.year, t.month, t.day),
            });
        }
    }
}

/// Called when Rune builds the view; scroll positions stay live through their layout callbacks.
pub(in crate::ui) fn capture(st: &State) {
    let (Some(frames), Some(_)) = (&st.speed_frames, &st.speed) else {
        return;
    };
    frames.borrow_mut().view = Some(View {
        place: Place::of(st),
        ready: ready(st),
        signin: st.signin.open,
        hidden: st.hidden,
        position: Position::of(st),
        now: st.device.now,
        zone: st.device.zone,
    });
}

/// Apply observations on the next ordinary poll or save, never on a wake of our own.
pub(super) fn flush(st: &mut State) {
    let (Some(frames), Some(speed)) = (&st.speed_frames, &mut st.speed) else {
        return;
    };
    let pending = std::mem::take(&mut frames.borrow_mut().pending);
    let tracker = speed.get_mut();
    for drawn in pending {
        tracker.observed(drawn);
    }
}

impl Tracker {
    fn observed(&mut self, drawn: Drawn) {
        let Drawn {
            view,
            position,
            began,
            wall,
            clock,
            day,
        } = drawn;
        if view.hidden {
            self.gone();
            return;
        }
        let same = self
            .place
            .as_ref()
            .is_some_and(|old| match (old, &view.place) {
                (
                    Place::Channel(channel::Place::Channel(a, _)),
                    Place::Channel(channel::Place::Channel(b, _)),
                ) => a == b,
                (a, b) => a == b,
            });
        if !same {
            self.opening = (self.place.is_some() && self.start.is_none())
                .then(|| view.place.timing().map(|kind| (kind, began)))
                .flatten();
            self.place = Some(view.place);
            self.scroll = None;
        }
        if view.signin || matches!(self.place, Some(Place::Other(_))) {
            self.start = None;
            self.opening = None;
        }
        if view.ready {
            if let Some(took) = self.start.take().and_then(|s| wall.duration_since(s).ok()) {
                self.timing_day(&day, Timing::Content, took);
            }
            if let Some((kind, began)) = self.opening.take() {
                self.timing_day(&day, kind, clock.saturating_duration_since(began));
            }
        }
        self.scroll_at(position, || day, clock);
    }
}
