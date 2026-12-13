//! The widths of the Mac's columns and the boundaries that drag them (console-api.md, Resizing;
//! Amendment D-735-1): the left column, 180 to 340 points, and the boundary between the channel
//! and the thread, the channel at least 320 and the thread at least 460. Each width is kept on
//! the device. A kept width that no longer fits the window is clamped where it is drawn and kept
//! as it was, so a wider window brings it back.

use rune::prefs::Prefs;
use rune::{Cursor, Drag, El, Phase, Tx, el};

use super::State;

/// The left column: its width at first, and its least and greatest.
pub const LEFT: f32 = 300.0;
const LEFT_MIN: f32 = 180.0;
const LEFT_MAX: f32 = 340.0;
/// The least the channel narrows to beside a thread.
const CHANNEL_MIN: f32 = 320.0;
/// The thread's width at first, and its least.
pub const THREAD: f32 = 440.0;
const THREAD_MIN: f32 = 460.0;
/// The handle is the boundary itself, this wide, centred on it; the panes draw its line.
const HANDLE: f32 = 8.0;

/// Where the kept widths live in the app's settings.
const LEFT_KEY: &str = "width:left";
const THREAD_KEY: &str = "width:thread";

/// The widths kept on the device, as stored: what a drag last left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Widths {
    pub left: f32,
    pub thread: f32,
}

impl Widths {
    /// The widths kept in `prefs`, or the widths at first.
    pub fn kept(prefs: &Prefs) -> Widths {
        Widths {
            left: prefs
                .get::<f32>(LEFT_KEY)
                .filter(|w| w.is_finite())
                .unwrap_or(LEFT),
            thread: prefs
                .get::<f32>(THREAD_KEY)
                .filter(|w| w.is_finite())
                .unwrap_or(THREAD),
        }
    }

    /// The left column's width as drawn.
    pub fn left(&self) -> f32 {
        self.left.clamp(LEFT_MIN, LEFT_MAX)
    }

    /// Whether a thread sits beside the channel in a window `width` points wide; when not, it
    /// covers the channel and the left column stays.
    pub fn beside(&self, width: f32) -> bool {
        self.left() + CHANNEL_MIN + THREAD_MIN <= width
    }

    /// The greatest the thread may be in a window `width` points wide: the channel keeps 320.
    fn thread_max(&self, width: f32) -> f32 {
        (width - self.left() - CHANNEL_MIN).max(THREAD_MIN)
    }

    /// The thread's width as drawn beside the channel in a window `width` points wide.
    pub fn thread(&self, width: f32) -> f32 {
        self.thread.clamp(THREAD_MIN, self.thread_max(width))
    }
}

/// Which boundary a handle moves.
#[derive(Clone, Copy)]
enum Edge {
    Left,
    Thread,
}

/// The handle on the left column's edge, `x` points from the row's leading edge.
pub fn left_handle(x: f32) -> El {
    handle(Edge::Left, x, "Resize the left column")
}

/// The handle between the channel and the thread, `x` points from the row's leading edge.
pub fn thread_handle(x: f32) -> El {
    handle(Edge::Thread, x, "Resize the thread")
}

fn handle(edge: Edge, x: f32, label: &str) -> El {
    let key = match edge {
        Edge::Left => "left-handle",
        Edge::Thread => "thread-handle",
    };
    el().key(key)
        .pin(Some(x - HANDLE / 2.0), Some(0.0), None, Some(0.0))
        .w(HANDLE)
        .role("separator")
        .label(label)
        .cursor(Cursor::ResizeEw)
        .hit()
        .on_drag(move |st: &mut State, d: &mut Drag, _: &mut Tx| drag(st, edge, d))
}

/// Moves `edge` by the pointer's travel since the press, within its limits at the window's
/// width now, and keeps the width on the device.
fn drag(st: &mut State, edge: Edge, d: &mut Drag) {
    let width = st.width.get();
    let w = st.widths;
    if d.phase == Phase::Down {
        d.data = match edge {
            Edge::Left => w.left(),
            Edge::Thread => w.thread(width),
        };
        return;
    }
    if d.cancelled() {
        return;
    }
    match edge {
        Edge::Left => {
            st.widths.left = (d.data + d.dx).clamp(LEFT_MIN, LEFT_MAX);
            let left = st.widths.left;
            st.put(LEFT_KEY, &left);
        }
        // The thread is on the trailing side: a drag toward the leading edge widens it.
        Edge::Thread => {
            st.widths.thread = (d.data - d.dx).clamp(THREAD_MIN, w.thread_max(width));
            let thread = st.widths.thread;
            st.put(THREAD_KEY, &thread);
        }
    }
}

/// Fails when two panes drawn side by side differ in their top or height: the left column, the
/// main column, and the thread beside it share the window's height.
#[cfg(test)]
pub(crate) fn level(rt: &rune::Runtime<State>, name: &str) {
    let panes: Vec<(String, [f32; 4])> = rt
        .elements()
        .into_iter()
        .filter_map(|e| match e.key.as_deref() {
            Some(k @ ("home" | "main" | "rail")) => Some((k.to_owned(), e.rect)),
            _ => None,
        })
        .collect();
    for (a, ra) in &panes {
        for (b, rb) in &panes {
            let apart = ra[0] + ra[2] <= rb[0] + 0.5 || rb[0] + rb[2] <= ra[0] + 0.5;
            if a < b && apart {
                assert!(
                    (ra[1] - rb[1]).abs() < 0.5 && (ra[3] - rb[3]).abs() < 0.5,
                    "{name}: {a} {ra:?} and {b} {rb:?} sit side by side at different heights"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::Screen;
    use crate::ui::thread::Read as ThreadRead;
    use crate::ui_tests::{
        KEPT, WIDE, has, home_ready, home_settled, kept, read, rect, runtime, until,
    };

    /// Drags the handle `key` by `dx` points, from its middle.
    fn drag_by(rt: &mut rune::Runtime<State>, key: &str, dx: f32) {
        let [x, y, w, h] = rect(rt, key);
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(x + dx / 2.0, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(x + dx, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x + dx, y);
        rt.frame(1.0 / 60.0);
    }

    /// Lets the columns' width changes run out.
    fn settle(rt: &mut rune::Runtime<State>) {
        for _ in 0..4 {
            rt.frame(1.0);
        }
    }

    fn open_thread(rt: &mut rune::Runtime<State>) {
        rt.click("owed-1");
        until(
            rt,
            |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, ThreadRead::Ready(_))),
        );
    }

    fn stored(rt: &mut rune::Runtime<State>) -> (Option<f32>, Option<f32>) {
        read(rt, |st| {
            (
                st.prefs.get::<f32>(LEFT_KEY),
                st.prefs.get::<f32>(THREAD_KEY),
            )
        })
    }

    #[test]
    fn both_boundaries_drag_within_their_limits_and_are_kept() {
        let mut rt = home_ready(WIDE);
        open_thread(&mut rt);
        // The 440 at first is under the thread's least, so it draws at 460.
        assert_eq!(rect(&rt, "rail")[2], THREAD_MIN);
        assert_eq!(rect(&rt, "home")[2], LEFT);

        drag_by(&mut rt, "left-handle", -50.0);
        assert_eq!(rect(&rt, "home")[2], 250.0);
        assert_eq!(rect(&rt, "main")[0], 250.0);
        drag_by(&mut rt, "left-handle", -500.0);
        assert_eq!(rect(&rt, "home")[2], LEFT_MIN);
        drag_by(&mut rt, "left-handle", 500.0);
        assert_eq!(rect(&rt, "home")[2], LEFT_MAX);
        drag_by(&mut rt, "left-handle", -160.0);
        assert_eq!(rect(&rt, "home")[2], LEFT_MIN);

        drag_by(&mut rt, "thread-handle", -100.0);
        assert_eq!(rect(&rt, "rail")[2], 560.0);
        assert_eq!(rect(&rt, "rail")[0], 1200.0 - 560.0);
        // Never so wide that the channel is under 320, nor narrower than 460.
        drag_by(&mut rt, "thread-handle", -1000.0);
        assert_eq!(rect(&rt, "main")[2], CHANNEL_MIN);
        assert_eq!(rect(&rt, "rail")[2], 1200.0 - LEFT_MIN - CHANNEL_MIN);
        assert_eq!(stored(&mut rt), (Some(LEFT_MIN), Some(700.0)));
        drag_by(&mut rt, "thread-handle", 1000.0);
        assert_eq!(rect(&rt, "rail")[2], THREAD_MIN);
        drag_by(&mut rt, "thread-handle", -240.0);
        assert_eq!(stored(&mut rt), (Some(LEFT_MIN), Some(700.0)));
    }

    #[test]
    fn kept_widths_return_and_a_narrow_window_clamps_them_without_forgetting() {
        let mut prefs = kept(KEPT);
        prefs.set(LEFT_KEY, &180.0f32).unwrap();
        prefs.set(THREAD_KEY, &700.0f32).unwrap();
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, prefs, (1000.0, 800.0));
        rt.update(|st, _| crate::ui::home::refresh(st));
        until(&mut rt, home_settled);
        open_thread(&mut rt);
        settle(&mut rt);
        // 180 + 320 + 460 fits 1000: beside, the thread clamped so the channel keeps 320.
        assert_eq!(rect(&rt, "home")[2], 180.0);
        assert_eq!(rect(&rt, "main")[2], CHANNEL_MIN);
        assert_eq!(rect(&rt, "rail")[2], 500.0);
        assert!(has(&rt, "thread-handle"));
        // Wider, the kept width comes back.
        rt.set_viewport((1400.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "rail")[2], 700.0);
        // Narrower than left + 320 + 460, the thread covers the channel; the left column stays.
        rt.set_viewport((950.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "rail"), rect(&rt, "main"));
        assert_eq!(rect(&rt, "home")[2], 180.0);
        assert!(!has(&rt, "thread-handle"));
        assert_eq!(stored(&mut rt), (Some(180.0), Some(700.0)));
    }

    fn widths(left: f32, thread: f32) -> Widths {
        Widths { left, thread }
    }

    #[test]
    fn the_thread_sits_beside_while_left_320_and_460_fit() {
        let w = widths(LEFT, THREAD);
        assert!(w.beside(1080.0) && !w.beside(1079.0));
        let w = widths(180.0, THREAD);
        assert!(w.beside(960.0) && !w.beside(959.0));
    }

    #[test]
    fn a_kept_width_that_no_longer_fits_is_clamped_where_drawn_and_kept() {
        let w = widths(LEFT, 700.0);
        assert_eq!(w.thread(1400.0), 700.0);
        assert_eq!(w.thread(1200.0), 1200.0 - LEFT - CHANNEL_MIN);
        assert_eq!(w.thread, 700.0);
        assert_eq!(widths(LEFT, 100.0).thread(1400.0), THREAD_MIN);
        assert_eq!(widths(900.0, THREAD).left(), LEFT_MAX);
        assert_eq!(widths(0.0, THREAD).left(), LEFT_MIN);
    }
}
