//! The widths of the Mac's columns and the boundaries that drag them (console-api.md, Resizing;
//! Amendment D-735-1): the left column, 180 to 340 points, the boundary between the channel
//! and the thread, the channel at least 320 and the thread at least 460, and the one between the
//! Tickets list and the ticket beside it, with the same two limits (t-1492). Each is the width of
//! its card, with the room around the cards (`CARD_GAP`, twice) on top. Each width is kept on
//! the device. A kept width that no longer fits the window is clamped where it is drawn and kept
//! as it was, so a wider window brings it back.
//!
//! It also says whether the thread fits beside the channel.

use std::cell::Cell;

use rune::prefs::Prefs;
use rune::{Color, Cursor, Drag, El, Key, KeyEvent, Orientation, Phase, Tx, el, row};
use rune_kit::Kit;

use super::State;

/// The left column: its width at first, and its least and greatest.
pub const LEFT: f32 = 300.0;
const LEFT_MIN: f32 = 180.0;
const LEFT_MAX: f32 = 340.0;
/// The least the channel narrows to beside a thread, and the Tickets list beside a ticket.
const CHANNEL_MIN: f32 = 320.0;
/// The second card's width at first, and its least, a thread's or a ticket's (console-api.md,
/// "Two cards").
pub const THREAD: f32 = 560.0;
const THREAD_MIN: f32 = 460.0;
/// The handle is the boundary itself, this wide, centred on it; the panes draw its line.
const HANDLE: f32 = 8.0;
/// The room round the two cards that the widths do not count: right of the channel's card and
/// right of the thread's.
const GAPS: f32 = 2.0 * super::CARD_GAP;
/// The line a handle shows in the accent colour while hovered, dragged or focused.
const LINE: f32 = 2.0;
/// What an arrow key moves a boundary by.
const STEP: f32 = 16.0;

/// Where the kept widths live in the app's settings.
const LEFT_KEY: &str = "width:left";
const THREAD_KEY: &str = "width:thread";
const TICKET_KEY: &str = "width:ticket";

/// The widths kept on the device, as stored: what a drag last left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Widths {
    pub left: f32,
    pub thread: f32,
    pub ticket: f32,
    /// The boundary being dragged, and the width kept when its press began, so a press that
    /// moves nothing, or a drag that is cancelled, leaves the kept width as it was.
    held: Option<(Edge, f32)>,
}

impl Widths {
    /// The widths kept in `prefs`, or the widths at first.
    pub fn kept(prefs: &Prefs) -> Widths {
        Widths {
            held: None,
            left: crate::prefs::get::<f32>(prefs, LEFT_KEY)
                .filter(|w| w.is_finite())
                .unwrap_or(LEFT),
            thread: crate::prefs::get::<f32>(prefs, THREAD_KEY)
                .filter(|w| w.is_finite())
                .unwrap_or(THREAD),
            ticket: crate::prefs::get::<f32>(prefs, TICKET_KEY)
                .filter(|w| w.is_finite())
                .unwrap_or(THREAD),
        }
    }

    /// The left column's width as drawn.
    pub fn left(&self) -> f32 {
        self.left.clamp(LEFT_MIN, LEFT_MAX)
    }

    /// Whether a thread sits beside the channel in a window `width` points wide; when not, it
    /// covers the channel and the left column stays. A ticket never covers its list, but its
    /// boundary drags only while this holds.
    pub fn beside(&self, width: f32) -> bool {
        self.left() + CHANNEL_MIN + THREAD_MIN + GAPS <= width
    }

    /// The greatest the second card may be in a window `width` points wide: the channel, or the
    /// Tickets list, keeps 320.
    fn second_max(&self, width: f32) -> f32 {
        (width - self.left() - CHANNEL_MIN - GAPS).max(THREAD_MIN)
    }

    /// The thread card's width as drawn beside the channel in a window `width` points wide: the
    /// width kept, 560 at first, within the thread's least, 460, and the window's room.
    pub fn thread(&self, width: f32) -> f32 {
        self.thread.clamp(THREAD_MIN, self.second_max(width))
    }

    /// The ticket card's width as drawn beside the Tickets list, by the thread's rule. Where
    /// the list cannot keep 320 it holds at 460 and the list takes what is left.
    pub fn ticket(&self, width: f32) -> f32 {
        self.ticket.clamp(THREAD_MIN, self.second_max(width))
    }

    /// A role's sheet's card width as drawn beside its Direct page: the thread's, narrowed
    /// below the thread's least where the window has less room, so the conversation stays beside
    /// it from 900 points (console-api.md, "A role's sheet").
    pub fn sheet(&self, width: f32) -> f32 {
        self.thread(width)
            .min(width - self.left() - CHANNEL_MIN - GAPS)
    }
}

thread_local! { static FITS: Cell<(bool, bool)> = const { Cell::new((false, false)) }; }

/// Sets, as the wide window is drawn, whether a thread fits beside its channel there, and
/// whether the thread on top was expanded over it.
pub fn set_fits(fits: bool, solo: bool) {
    FITS.with(|f| f.set((fits, solo)));
}

/// Whether a thread fitted beside its channel as the window was last drawn: the thread's
/// Expand shows only then (console-api.md, Expand).
pub fn fits() -> bool {
    FITS.with(Cell::get).0
}

/// Whether the thread on top was drawn expanded over its channel; it then reads "Collapse
/// thread".
pub fn solo() -> bool {
    FITS.with(Cell::get).1
}

/// Which boundary a handle moves.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Edge {
    Left,
    Thread,
    Ticket,
}

/// The handle on the left column's edge, `x` points from the row's leading edge, in a window
/// `width` points wide.
pub fn left_handle(k: &Kit, w: &Widths, width: f32, x: f32) -> El {
    handle(k, Edge::Left, w, width, x, "Resize the left column")
}

/// The handle between the channel and the thread, `x` points from the row's leading edge.
pub fn thread_handle(k: &Kit, w: &Widths, width: f32, x: f32) -> El {
    handle(k, Edge::Thread, w, width, x, "Resize the thread")
}

/// The handle between the Tickets list and the ticket beside it.
pub fn ticket_handle(k: &Kit, w: &Widths, width: f32, x: f32) -> El {
    handle(k, Edge::Ticket, w, width, x, "Resize the ticket")
}

impl Widths {
    /// The width kept for `edge`, and where it is kept on the device.
    fn slot(&mut self, edge: Edge) -> (&mut f32, &'static str) {
        match edge {
            Edge::Left => (&mut self.left, LEFT_KEY),
            Edge::Thread => (&mut self.thread, THREAD_KEY),
            Edge::Ticket => (&mut self.ticket, TICKET_KEY),
        }
    }

    /// What `edge` is drawn at in a window `width` points wide, and the least and greatest it
    /// may be.
    fn span(&self, edge: Edge, width: f32) -> (f32, f32, f32) {
        match edge {
            Edge::Left => (self.left(), LEFT_MIN, LEFT_MAX),
            Edge::Thread => (self.thread(width), THREAD_MIN, self.second_max(width)),
            Edge::Ticket => (self.ticket(width), THREAD_MIN, self.second_max(width)),
        }
    }
}

fn handle(k: &Kit, edge: Edge, w: &Widths, width: f32, x: f32, label: &str) -> El {
    let (key, name) = match edge {
        Edge::Left => ("left-handle", "left-line"),
        Edge::Thread => ("thread-handle", "thread-line"),
        Edge::Ticket => ("ticket-handle", "ticket-line"),
    };
    let (now, least, most) = w.span(edge, width);
    let accent = k.c.border_focus;
    let held = matches!(w.held, Some((e, _)) if e == edge);
    // The line is the boundary's own 2 points, centred in the 8 point handle.
    let line = el()
        .key(name)
        .w(LINE)
        .h_full()
        .fill(if held { accent } else { Color::TRANSPARENT })
        .group_fill(accent);
    row()
        .key(key)
        .pin(Some(x - HANDLE / 2.0), Some(0.0), None, Some(0.0))
        .w(HANDLE)
        .justify_center()
        .hover_group()
        .child(line)
        .role("separator")
        .orientation(Orientation::Vertical)
        .label(label)
        .range_value(f64::from(now), f64::from(least), f64::from(most))
        .range_step(f64::from(STEP))
        .cursor(Cursor::ResizeEw)
        .focusable(true)
        .focus_ring(2.0, -2.0, accent)
        .hit()
        .on_drag(move |st: &mut State, d: &mut Drag, _: &mut Tx| drag(st, edge, d))
        .on_key(move |st: &mut State, ev: &KeyEvent, _: &mut Tx| step(st, edge, ev))
}

/// Keeps `edge` at `to`, as the user's own width, unless it already is.
fn keep(st: &mut State, edge: Edge, to: f32) {
    let (slot, key) = st.widths.slot(edge);
    if *slot != to {
        *slot = to;
        st.put(key, &to);
    }
}

/// The arrow keys move a focused boundary by 16 points, Home and End take it to its least and
/// greatest (console-api.md, The keyboard). Right moves it toward the trailing edge.
fn step(st: &mut State, edge: Edge, ev: &KeyEvent) -> bool {
    if ev.mods.cmd || ev.mods.alt || ev.mods.ctrl {
        return false;
    }
    let width = st.width.get();
    let (now, least, most) = st.widths.span(edge, width);
    // The second card is on the trailing side: moving its boundary toward the leading edge
    // widens it.
    let toward = match edge {
        Edge::Left => 1.0,
        Edge::Thread | Edge::Ticket => -1.0,
    };
    let to = match ev.key {
        Key::Left => now - toward * STEP,
        Key::Right => now + toward * STEP,
        Key::Home => least,
        Key::End => most,
        _ => return false,
    };
    keep(st, edge, to.clamp(least, most));
    true
}

/// Moves `edge` by the pointer's travel since the press, within its limits at the window's
/// width now, and keeps the width on the device. A press that moves nothing, or a drag that is
/// cancelled, leaves the width kept as it was.
fn drag(st: &mut State, edge: Edge, d: &mut Drag) {
    let width = st.width.get();
    if d.phase == Phase::Down {
        let kept = *st.widths.slot(edge).0;
        st.widths.held = Some((edge, kept));
        d.data = st.widths.span(edge, width).0;
        return;
    }
    let Some((_, from)) = st.widths.held else {
        return;
    };
    let to = if d.cancelled() || d.dx == 0.0 {
        from
    } else {
        match edge {
            Edge::Left => d.data + d.dx,
            // The second card is on the trailing side: a drag toward the leading edge widens it.
            Edge::Thread | Edge::Ticket => d.data - d.dx,
        }
    };
    let (_, least, most) = st.widths.span(edge, width);
    let to = if to == from {
        from
    } else {
        to.clamp(least, most)
    };
    keep(st, edge, to);
    if d.phase == Phase::Up {
        st.widths.held = None;
    }
}

/// Fails when two panes drawn side by side differ in their top or height: the left column, the
/// main column, and the thread beside it share the window's height.
#[cfg(test)]
pub(crate) fn level(rt: &rune::Runtime<State>, name: &str) {
    let panes: Vec<(String, [f32; 4])> = crate::ui_tests::on_screen(rt)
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

    use rune::Key;

    use super::*;
    use crate::fixtures::Fake;
    use crate::ui::Screen;
    use crate::ui::thread::Read as ThreadRead;
    use crate::ui_tests::{
        KEPT, WIDE, has, home_ready, home_settled, kept, read, rect, runtime, until,
    };

    const GAP: f32 = crate::ui::CARD_GAP;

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
        crate::ui_tests::inbox(rt);
        crate::ui_tests::tap(rt, "owed-1");
        until(
            rt,
            |st| matches!(st.top(), Screen::Thread(t) if matches!(t.read, ThreadRead::Ready(_))),
        );
    }

    fn stored(rt: &mut rune::Runtime<State>) -> (Option<f32>, Option<f32>) {
        read(rt, |st| {
            (
                crate::prefs::get::<f32>(&st.prefs, LEFT_KEY),
                crate::prefs::get::<f32>(&st.prefs, THREAD_KEY),
            )
        })
    }

    #[test]
    fn both_boundaries_drag_within_their_limits_and_are_kept() {
        let mut rt = home_ready(WIDE);
        open_thread(&mut rt);
        // The thread card starts at 560 when it fits, and a width set by hand is never under 460.
        // Each card has 8 points of room beside it, which the pane holding it counts.
        settle(&mut rt);
        assert_eq!(rect(&rt, "side-card")[2], THREAD);
        assert_eq!(rect(&rt, "rail")[2], THREAD + GAP);
        assert_eq!(rect(&rt, "main-card")[2], 1200.0 - LEFT - THREAD - GAPS);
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
        assert_eq!(rect(&rt, "side-card")[2], THREAD + 100.0);
        assert_eq!(rect(&rt, "rail")[0], 1200.0 - (THREAD + 100.0 + GAP));
        // Never so wide that the channel card is under 320, nor the thread card under 460.
        let most = 1200.0 - LEFT_MIN - CHANNEL_MIN - GAPS;
        drag_by(&mut rt, "thread-handle", -1000.0);
        assert_eq!(rect(&rt, "main-card")[2], CHANNEL_MIN);
        assert_eq!(rect(&rt, "side-card")[2], most);
        assert_eq!(stored(&mut rt), (Some(LEFT_MIN), Some(most)));
        drag_by(&mut rt, "thread-handle", 1000.0);
        assert_eq!(rect(&rt, "side-card")[2], THREAD_MIN);
        drag_by(&mut rt, "thread-handle", -240.0);
        assert_eq!(stored(&mut rt), (Some(LEFT_MIN), Some(most)));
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
        // 180 + 320 + 460 and the room round the cards fit 1000: beside, the thread card
        // clamped so the channel card keeps 320.
        assert_eq!(rect(&rt, "home")[2], 180.0);
        assert_eq!(rect(&rt, "main-card")[2], CHANNEL_MIN);
        assert_eq!(
            rect(&rt, "side-card")[2],
            1000.0 - 180.0 - CHANNEL_MIN - GAPS
        );
        assert!(has(&rt, "thread-handle"));
        // Wider, the kept width comes back.
        rt.set_viewport((1400.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "side-card")[2], 700.0);
        // Narrower than left + 320 + 460 and the room round the cards, the thread covers the
        // channel; the left column stays.
        rt.set_viewport((950.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "side-card"), rect(&rt, "main-card"));
        assert_eq!(rect(&rt, "home")[2], 180.0);
        assert!(!has(&rt, "thread-handle"));
        assert_eq!(stored(&mut rt), (Some(180.0), Some(700.0)));
    }

    /// Opens the app on a wide window with `prefs` and a thread open.
    fn launch_with(prefs: Prefs, size: (f32, f32)) -> rune::Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, prefs, size);
        rt.update(|st, _| crate::ui::home::refresh(st));
        until(&mut rt, home_settled);
        open_thread(&mut rt);
        settle(&mut rt);
        rt
    }

    fn with_widths(left: f32, thread: f32) -> Prefs {
        let mut prefs = kept(KEPT);
        prefs.set(LEFT_KEY, &left).unwrap();
        prefs.set(THREAD_KEY, &thread).unwrap();
        prefs
    }

    #[test]
    fn a_dragged_width_is_there_when_the_app_opens_again() {
        let dir = std::env::temp_dir().join(format!("yard-app-split-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = Prefs::at(file.clone());
        prefs.set("origin", KEPT).unwrap();
        let mut first = launch_with(prefs, WIDE);
        drag_by(&mut first, "left-handle", -60.0);
        drag_by(&mut first, "thread-handle", -50.0);
        assert_eq!(rect(&first, "home")[2], 240.0);
        assert_eq!(rect(&first, "side-card")[2], 610.0);
        drop(first);
        // Another run, on the file the first one wrote.
        let mut second = launch_with(Prefs::at(file), WIDE);
        settle(&mut second);
        assert_eq!(rect(&second, "home")[2], 240.0);
        assert_eq!(rect(&second, "side-card")[2], 610.0);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_press_that_moves_nothing_keeps_the_width_as_stored() {
        // 700 is kept; a 1000 point window draws the thread card at 484.
        let mut rt = launch_with(with_widths(180.0, 700.0), (1000.0, 800.0));
        assert_eq!(rect(&rt, "side-card")[2], 484.0);
        drag_by(&mut rt, "thread-handle", 0.0);
        assert_eq!(stored(&mut rt), (Some(180.0), Some(700.0)));
        rt.set_viewport((1400.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "side-card")[2], 700.0);
    }

    #[test]
    fn a_cancelled_drag_goes_back_to_the_width_it_started_at() {
        let mut rt = launch_with(with_widths(180.0, 700.0), (1000.0, 800.0));
        let [x, y, w, h] = rect(&rt, "thread-handle");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(x + 100.0, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(stored(&mut rt).1, Some(460.0));
        rt.cancel_pointer();
        rt.frame(1.0 / 60.0);
        rt.pointer_up(x + 100.0, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(stored(&mut rt), (Some(180.0), Some(700.0)));
        settle(&mut rt);
        assert_eq!(rect(&rt, "side-card")[2], 484.0);
    }

    fn line_fill(rt: &rune::Runtime<State>, key: &str) -> Option<rune::Color> {
        let line = crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))
            .unwrap();
        line.effective_fill
    }

    #[test]
    fn a_boundary_shows_a_2_point_accent_line_while_hovered_or_dragged() {
        let mut rt = home_ready(WIDE);
        open_thread(&mut rt);
        settle(&mut rt);
        let [_, _, w, _] = rect(&rt, "thread-line");
        assert_eq!(w, LINE);
        let rest = line_fill(&rt, "thread-line");
        let [x, y, w, h] = rect(&rt, "thread-handle");
        let (x, y) = (x + w / 2.0, y + h / 2.0);
        // Hovered: the line takes the accent colour, and the other boundary's does not.
        rt.pointer_move(x, y);
        settle(&mut rt);
        assert_ne!(line_fill(&rt, "thread-line"), rest);
        assert_eq!(line_fill(&rt, "left-line"), rest);
        // Dragged: it keeps it with the pointer away from where the handle was.
        let hovered = line_fill(&rt, "thread-line");
        rt.pointer_down(x, y);
        rt.frame(1.0 / 60.0);
        rt.pointer_move(x - 40.0, y);
        rt.frame(1.0 / 60.0);
        settle(&mut rt);
        let held = line_fill(&rt, "thread-line").unwrap();
        let hovered = hovered.unwrap();
        assert!((held.r - hovered.r).abs() < 0.01 && (held.b - hovered.b).abs() < 0.01);
        assert!(held.a >= hovered.a && held.a > 0.99, "{held:?} {hovered:?}");
        rt.pointer_up(x - 40.0, y);
        rt.pointer_move(5.0, 5.0);
        settle(&mut rt);
        assert_eq!(line_fill(&rt, "thread-line"), rest);
    }

    fn focused(rt: &rune::Runtime<State>) -> Option<String> {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key)
    }

    fn value_of(rt: &rune::Runtime<State>, label: &str) -> (f64, f64, f64) {
        fn find<'a>(
            n: &'a rune::rune_json::Value,
            label: &str,
        ) -> Option<&'a rune::rune_json::Value> {
            if n["name"] == label {
                return Some(n);
            }
            n["children"]
                .as_array()?
                .iter()
                .find_map(|c| find(c, label))
        }
        let tree = rt.accessibility_json();
        let node = find(&tree, label).unwrap_or_else(|| panic!("no {label} in {tree}"));
        assert_eq!(node["role"], "splitter", "{node}");
        let r = |i: usize| {
            node["range"][i]
                .as_f64()
                .unwrap_or_else(|| panic!("no range in {node}"))
        };
        assert_eq!(r(3), f64::from(STEP));
        (r(0), r(1), r(2))
    }

    fn key(rt: &mut rune::Runtime<State>, key: Key) {
        crate::ui_tests::press(rt, key);
        settle(rt);
    }

    #[test]
    fn a_focused_boundary_takes_the_arrow_keys_home_and_end_and_tells_its_value() {
        let mut rt = home_ready(WIDE);
        open_thread(&mut rt);
        settle(&mut rt);
        assert_eq!(
            value_of(&rt, "Resize the left column"),
            (300.0, 180.0, 340.0)
        );
        assert_eq!(value_of(&rt, "Resize the thread"), (560.0, 460.0, 564.0));
        // A press focuses the handle; with no movement it changes nothing.
        drag_by(&mut rt, "left-handle", 0.0);
        assert_eq!(focused(&rt).as_deref(), Some("left-handle"));
        assert_eq!(stored(&mut rt), (None, None));
        key(&mut rt, Key::Left);
        assert_eq!(rect(&rt, "home")[2], 300.0 - STEP);
        key(&mut rt, Key::Right);
        key(&mut rt, Key::Right);
        assert_eq!(rect(&rt, "home")[2], 300.0 + STEP);
        key(&mut rt, Key::Home);
        assert_eq!(rect(&rt, "home")[2], LEFT_MIN);
        key(&mut rt, Key::Left);
        assert_eq!(rect(&rt, "home")[2], LEFT_MIN);
        key(&mut rt, Key::End);
        assert_eq!(rect(&rt, "home")[2], LEFT_MAX);
        assert_eq!(value_of(&rt, "Resize the left column").0, 340.0);
        assert_eq!(stored(&mut rt).0, Some(340.0));
        // The thread's boundary: Left moves it toward the leading edge, widening the thread.
        drag_by(&mut rt, "thread-handle", 0.0);
        assert_eq!(focused(&rt).as_deref(), Some("thread-handle"));
        // The left column at 340 leaves the thread card at most 524; Left from 560 takes it
        // there, and no further.
        key(&mut rt, Key::Left);
        assert_eq!(
            rect(&rt, "side-card")[2],
            1200.0 - 340.0 - CHANNEL_MIN - GAPS
        );
        key(&mut rt, Key::Home);
        assert_eq!(rect(&rt, "side-card")[2], THREAD_MIN);
        key(&mut rt, Key::Left);
        assert_eq!(rect(&rt, "side-card")[2], THREAD_MIN + STEP);
        key(&mut rt, Key::Right);
        assert_eq!(rect(&rt, "side-card")[2], THREAD_MIN);
        key(&mut rt, Key::Right);
        assert_eq!(rect(&rt, "side-card")[2], THREAD_MIN);
        key(&mut rt, Key::End);
        assert_eq!(rect(&rt, "main-card")[2], CHANNEL_MIN);
        key(&mut rt, Key::Home);
        assert_eq!(rect(&rt, "side-card")[2], THREAD_MIN);
        assert_eq!(stored(&mut rt), (Some(LEFT_MAX), Some(THREAD_MIN)));
    }

    fn widths(left: f32, thread: f32) -> Widths {
        Widths {
            left,
            thread,
            ticket: THREAD,
            held: None,
        }
    }

    #[test]
    fn the_thread_sits_beside_while_left_320_and_460_fit() {
        let w = widths(LEFT, THREAD);
        assert!(w.beside(1096.0) && !w.beside(1095.0));
        let w = widths(180.0, THREAD);
        assert!(w.beside(976.0) && !w.beside(975.0));
    }

    #[test]
    fn a_kept_width_that_no_longer_fits_is_clamped_where_drawn_and_kept() {
        let w = widths(LEFT, 700.0);
        assert_eq!(w.thread(1400.0), 700.0);
        assert_eq!(w.thread(1200.0), 1200.0 - LEFT - CHANNEL_MIN - GAPS);
        assert_eq!(w.thread, 700.0);
        assert_eq!(widths(LEFT, 100.0).thread(1400.0), THREAD_MIN);
        // The width at first draws as it is while it fits; a width set by hand is not under 460.
        assert_eq!(widths(LEFT, THREAD).thread(1200.0), THREAD);
        // At the least that fits, the thread card is its least, 460.
        assert_eq!(widths(LEFT, THREAD).thread(1096.0), THREAD_MIN);
        assert_eq!(widths(LEFT, 450.0).thread(1200.0), THREAD_MIN);
        assert_eq!(widths(900.0, THREAD).left(), LEFT_MAX);
        assert_eq!(widths(0.0, THREAD).left(), LEFT_MIN);
    }

    /// The app on the Tickets list with ticket t-55 open beside it.
    fn ticket_beside(prefs: Prefs, size: (f32, f32)) -> rune::Runtime<State> {
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, prefs, size);
        rt.update(|st, _| crate::ui::home::refresh(st));
        until(&mut rt, home_settled);
        rt.update(|st, _| crate::ui::tickets::open(st));
        open_row(&mut rt);
        rt
    }

    fn open_row(rt: &mut rune::Runtime<State>) {
        until(rt, crate::ui::tickets::settled);
        crate::ui_tests::click(rt, "tickets-row-t-55");
        until(rt, |st| {
            matches!(st.top(), Screen::Ticket(t)
                if !matches!(t.read, crate::ui::ticket::Read::Loading))
        });
        settle(rt);
    }

    fn stored_ticket(rt: &mut rune::Runtime<State>) -> Option<f32> {
        read(rt, |st| crate::prefs::get::<f32>(&st.prefs, TICKET_KEY))
    }

    #[test]
    fn the_tickets_boundary_drags_within_both_limits_and_leaves_the_threads() {
        let mut rt = ticket_beside(with_widths(300.0, 500.0), (1400.0, 800.0));
        assert_eq!(rect(&rt, "card")[2], THREAD + GAP);
        drag_by(&mut rt, "ticket-handle", -100.0);
        assert_eq!(rect(&rt, "card")[2], THREAD + 100.0 + GAP);
        drag_by(&mut rt, "ticket-handle", -1000.0);
        let most = 1400.0 - 300.0 - CHANNEL_MIN - GAPS;
        assert_eq!(rect(&rt, "card")[2], most + GAP);
        assert_eq!(rect(&rt, "main")[2], CHANNEL_MIN + GAP);
        drag_by(&mut rt, "ticket-handle", 1000.0);
        assert_eq!(rect(&rt, "card")[2], THREAD_MIN + GAP);
        assert_eq!(stored_ticket(&mut rt), Some(THREAD_MIN));
        assert_eq!(stored(&mut rt), (Some(300.0), Some(500.0)));
        assert_eq!(read(&mut rt, |st| st.widths.thread), 500.0);
    }

    #[test]
    fn the_tickets_boundary_takes_the_keyboard_and_tells_its_value() {
        let mut rt = ticket_beside(kept(KEPT), (1400.0, 800.0));
        let most = 1400.0 - LEFT - CHANNEL_MIN - GAPS;
        assert_eq!(
            value_of(&rt, "Resize the ticket"),
            (560.0, 460.0, f64::from(most))
        );
        drag_by(&mut rt, "ticket-handle", 0.0);
        assert_eq!(focused(&rt).as_deref(), Some("ticket-handle"));
        assert_eq!(stored_ticket(&mut rt), None);
        key(&mut rt, Key::Left);
        assert_eq!(rect(&rt, "card")[2], THREAD + STEP + GAP);
        key(&mut rt, Key::Right);
        assert_eq!(rect(&rt, "card")[2], THREAD + GAP);
        key(&mut rt, Key::Home);
        assert_eq!(rect(&rt, "card")[2], THREAD_MIN + GAP);
        key(&mut rt, Key::End);
        assert_eq!(rect(&rt, "card")[2], most + GAP);
        assert_eq!(stored_ticket(&mut rt), Some(most));
    }

    #[test]
    fn the_tickets_width_returns_after_a_relaunch_and_a_narrow_window_keeps_it() {
        let dir = std::env::temp_dir().join(format!("yard-app-ticket-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("prefs.json");
        let mut prefs = Prefs::at(file.clone());
        prefs.set("origin", KEPT).unwrap();
        let mut first = ticket_beside(prefs, (1400.0, 800.0));
        drag_by(&mut first, "ticket-handle", -100.0);
        drop(first);
        let mut rt = ticket_beside(Prefs::at(file), (1400.0, 800.0));
        assert_eq!(rect(&rt, "card")[2], 660.0 + GAP);
        // 1200 leaves the list 320 beside a card of 564; 1000 leaves no room to drag.
        rt.set_viewport((1200.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "card")[2], 564.0 + GAP);
        rt.set_viewport((1000.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "card")[2], THREAD_MIN + GAP);
        assert!(!has(&rt, "ticket-handle"));
        assert_eq!(stored_ticket(&mut rt), Some(660.0));
        rt.set_viewport((1400.0, 800.0), 2.0);
        settle(&mut rt);
        assert_eq!(rect(&rt, "card")[2], 660.0 + GAP);
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn going_to_another_place_closes_the_open_thread() {
        let mut rt = home_ready(WIDE);
        open_thread(&mut rt);
        rt.update(|st: &mut State, _| {
            crate::ui::open_place(st, Screen::Stub(crate::ui::stub::Stub::new("Elsewhere")))
        });
        settle(&mut rt);
        read(&mut rt, |st| {
            assert!(
                !matches!(st.top(), Screen::Thread(_)),
                "a thread stays open after the owner goes to another place"
            )
        });
    }

    /// D-943-1: the widths saved by the old pin are the widths read after the move.
    #[test]
    fn old_widths_read() {
        let prefs = crate::prefs::tests::old_prefs("widths");
        let w = Widths::kept(&prefs);
        assert_eq!((w.left, w.thread), (200.0, 700.0));
    }
}
