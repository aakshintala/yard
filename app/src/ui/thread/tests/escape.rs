//! Escape closes the open thread (console-api.md, The thread beside its channel, Closing), after
//! whatever is open over it has taken its own. A post edit, the rail's panel and the search
//! panel are checked with their own tests, in `edit.rs`, `super::rail` and `crate::ui::search`.

use rune::Mods;

use super::*;
use crate::ui_tests::press;

/// A Mac window too narrow for the thread to sit beside its channel, which it then covers.
const COVERING: (f32, f32) = (900.0, 720.0);

fn frames(rt: &mut Runtime<State>) {
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
}

fn escape(rt: &mut Runtime<State>) {
    press(rt, Key::Escape);
    frames(rt);
}

/// `surface` is open over the thread: the first Escape closes it alone, the next the thread.
fn closes_first(rt: &mut Runtime<State>, surface: &str) {
    frames(rt);
    assert!(has(rt, surface), "{surface} is open");
    escape(rt);
    assert!(!has(rt, surface), "Escape closes {surface}");
    assert!(has(rt, "thread-bar"), "the thread stays after {surface}");
    escape(rt);
    assert!(
        !has(rt, "thread-bar"),
        "the next Escape closes the thread after {surface}"
    );
}

#[test]
fn escape_closes_a_thread_covering_or_expanded_over_its_channel() {
    for (size, expand) in [(COVERING, false), (WIDE, true)] {
        let fake = Arc::new(Fake::console());
        let mut rt = opened(&fake, size, 10);
        if expand {
            rt.click("thread-expand");
            frames(&mut rt);
        }
        assert!(has(&rt, "thread-bar"));
        escape(&mut rt);
        assert!(!has(&rt, "thread-bar"), "{size:?}, expanded: {expand}");
    }
}

#[test]
fn escape_closes_a_thread_with_its_reply_box_focused() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 10);
    crate::ui_tests::tap(&mut rt, "reply");
    frames(&mut rt);
    press(&mut rt, Key::Text("a".into()));
    escape(&mut rt);
    assert!(!has(&rt, "thread-bar"));
}

#[test]
fn the_threads_menu_takes_escape_first() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 10);
    crate::ui_tests::tap(&mut rt, "thread-more");
    closes_first(&mut rt, "thread-rename");
}

#[test]
fn a_dialog_takes_escape_first() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 10);
    crate::ui_tests::tap(&mut rt, "thread-more");
    frames(&mut rt);
    crate::ui_tests::tap(&mut rt, "thread-rename");
    closes_first(&mut rt, "thread-rename-save");
}

#[test]
fn a_posts_menu_takes_escape_first() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 90);
    let [x, y, w, h] = rect(&rt, "acts-91");
    rt.secondary_down(x + w / 2.0, y + h / 2.0);
    rt.secondary_up(x + w / 2.0, y + h / 2.0);
    closes_first(&mut rt, "menu-reply");
}

#[test]
fn the_at_list_takes_escape_first() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 10);
    crate::ui_tests::tap(&mut rt, "reply");
    frames(&mut rt);
    press(&mut rt, Key::Text("@".into()));
    closes_first(&mut rt, "reply-panel");
}

#[test]
fn the_hash_list_takes_escape_first() {
    // The channel's box, with the thread beside it: a reply box has no `#` list.
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 10);
    crate::ui_tests::tap(&mut rt, "compose-text");
    frames(&mut rt);
    press(&mut rt, Key::End);
    press(&mut rt, Key::Text("#".into()));
    frames(&mut rt);
    assert!(has(&rt, "choice-general"), "the box lists the channels");
    closes_first(&mut rt, "compose-panel");
}

#[test]
fn the_link_popover_takes_escape_first() {
    let fake = Arc::new(Fake::console());
    let mut rt = opened(&fake, WIDE, 10);
    crate::ui_tests::tap(&mut rt, "reply");
    frames(&mut rt);
    let mods = Mods {
        cmd: true,
        shift: true,
        ..Mods::default()
    };
    rt.key(rune::KeyEvent {
        key: Key::Text("u".into()),
        mods,
    });
    closes_first(&mut rt, "link-popover-content");
}

#[test]
fn a_sheet_takes_escape_first() {
    let fake = Arc::new(Fake::console());
    // Under 900 points "Thread details" in the ⋯ menu opens the rail as a full sheet.
    let mut rt = opened(&fake, (800.0, 720.0), 10);
    crate::ui_tests::tap(&mut rt, "thread-more");
    frames(&mut rt);
    crate::ui_tests::tap(&mut rt, "thread-details");
    closes_first(&mut rt, "thread-sheet-dialog");
}
