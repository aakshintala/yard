//! The helpers that find, tap and draw only what the screen shows (D-943-3), shared by every
//! screen's tests through `crate::ui_tests`.

use rune::Runtime;

use crate::ui::State;

/// Whether the screen shows element `at` of `all` (`rt.elements()`, whose `parent` indexes it
/// reads). Rune's navigation stack keeps the pages under the top one mounted, hidden and at zero
/// size, though a child such as a link in a post keeps a size of its own; an exiting element stays
/// listed while it leaves. So an element shows only when neither it nor an element it is in is
/// exiting or of zero size, and no test finds, clicks or draws one that does not.
pub(crate) fn shown(all: &[rune::ElementInfo], at: usize) -> bool {
    let mut at = Some(at);
    while let Some(i) = at {
        let e = &all[i];
        if e.exiting || e.rect[2] <= 0.0 || e.rect[3] <= 0.0 {
            return false;
        }
        at = e.parent;
    }
    true
}

/// The values a page's hold chips show, each inside the button that clears it.
pub(crate) fn hold_chips(all: &[rune::ElementInfo]) -> Vec<String> {
    let clears = |i: usize, value: &str| {
        let name = format!("Clear {value}");
        std::iter::successors(all[i].parent, |&p| all[p].parent)
            .any(|p| all[p].label.as_deref() == Some(&name))
    };
    (0..all.len())
        .filter(|&i| shown(all, i))
        .filter_map(|i| all[i].text.clone().filter(|value| clears(i, value)))
        .collect()
}

/// The elements the screen shows, in tree order.
pub(crate) fn on_screen(rt: &Runtime<State>) -> Vec<rune::ElementInfo> {
    let all = rt.elements();
    let keep: Vec<bool> = (0..all.len()).map(|i| shown(&all, i)).collect();
    all.into_iter()
        .zip(keep)
        .filter_map(|(e, k)| k.then_some(e))
        .collect()
}

/// The element keyed `key` that the screen shows.
pub(crate) fn element(rt: &Runtime<State>, key: &str) -> Option<rune::ElementInfo> {
    on_screen(rt)
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
}

/// Taps what shows of the element keyed `key` and draws a frame after.
#[track_caller]
pub(crate) fn click(rt: &mut Runtime<State>, key: &str) {
    tap(rt, key);
    rt.frame(1.0 / 60.0);
}

/// Taps the centre of what shows of the element keyed `key`, as a finger would, so a page the
/// navigation stack keeps hidden under the top one is never the one tapped. As Rune's own click,
/// it ends running animations and draws a frame before the tap and one after it.
#[track_caller]
pub(crate) fn tap(rt: &mut Runtime<State>, key: &str) {
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let e = element(rt, key).unwrap_or_else(|| panic!("cannot click {key:?}: not on the screen"));
    let [x, y, w, h] = e.visible;
    assert!(
        w > 0.0 && h > 0.0,
        "cannot click {key:?}: {:?} is clipped away",
        e.rect
    );
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
}

/// Puts a finger down on the centre of what shows of the element keyed `key` and lifts it, as
/// touch events (`tap` and `click` send the pointer's), and draws a frame after.
#[track_caller]
pub(crate) fn finger_tap(rt: &mut Runtime<State>, key: &str) {
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    let e = element(rt, key).unwrap_or_else(|| panic!("cannot tap {key:?}: not on the screen"));
    let [x, y, w, h] = e.visible;
    assert!(
        w > 0.0 && h > 0.0,
        "cannot tap {key:?}: {:?} is clipped away",
        e.rect
    );
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.05);
    rt.frame(1.0 / 60.0);
}
