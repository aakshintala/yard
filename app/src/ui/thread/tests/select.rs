//! Selecting words in the reply box by a double tap or by double and triple clicks.

use super::*;

const DRAFT: &str = "alpha bravo\ncharlie delta\necho";

/// A point on the line `line` of the reply field, inside its first word.
fn word_on(rt: &Runtime<State>, line: usize) -> (f32, f32) {
    let [x, y, _, h] = rect(rt, "reply");
    (x + 24.0, y + h / 3.0 * (line as f32 + 0.5))
}

fn selected(rt: &mut Runtime<State>) -> String {
    read(rt, |st| shown(st).unwrap().draft.selected().to_string())
}

/// Thread 10 on `size` with [`DRAFT`] written in its reply box.
fn with_draft(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    let mut rt = opened(fake, size, 10);
    rt.update(|st, _| set_draft(st, DRAFT));
    rt.frame(1.0 / 60.0);
    rt
}

/// The selection is `words` now, several frames later, and after a scheduled read of the thread
/// has been taken and drawn.
#[track_caller]
fn stays_selected(fake: &Fake, rt: &mut Runtime<State>, words: &str) {
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(selected(rt), words, "after ten frames");
    let reads = |fake: &Fake| {
        fake.asked()
            .iter()
            .filter(|u| u.ends_with("/api/topics/10"))
            .count()
    };
    let before = reads(fake);
    rt.frame(10.1);
    until(rt, |st| shown(st).is_some_and(|t| t.idle()));
    rt.frame(1.0 / 60.0);
    assert!(reads(fake) > before, "no scheduled read of the thread");
    assert_eq!(selected(rt), words, "after a poll and a redraw");
}

fn finger_tap_at(rt: &mut Runtime<State>, (x, y): (f32, f32)) {
    rt.touch(1, rune::TouchPhase::Started, x, y, 0.0);
    rt.touch(1, rune::TouchPhase::Ended, x, y, 0.05);
    rt.frame(1.0 / 60.0);
}

fn click_at(rt: &mut Runtime<State>, (x, y): (f32, f32), times: usize) {
    rt.pointer_move(x, y);
    for _ in 0..times {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn a_double_tap_in_the_open_phone_box_selects_a_word_that_stays_selected() {
    let fake = Arc::new(Fake::console());
    let mut rt = with_draft(&fake, PHONE);
    crate::ui_tests::finger_tap(&mut rt, "reply");
    // Past the time in which a tap counts with the one that opened the card.
    rt.frame(1.0);
    let at = word_on(&rt, 0);
    finger_tap_at(&mut rt, at);
    finger_tap_at(&mut rt, at);
    stays_selected(&fake, &mut rt, "alpha");
}

#[test]
fn a_triple_tap_in_the_open_phone_box_selects_a_paragraph_that_stays_selected() {
    let fake = Arc::new(Fake::console());
    let mut rt = with_draft(&fake, PHONE);
    crate::ui_tests::finger_tap(&mut rt, "reply");
    rt.frame(1.0);
    let at = word_on(&rt, 1);
    finger_tap_at(&mut rt, at);
    finger_tap_at(&mut rt, at);
    finger_tap_at(&mut rt, at);
    stays_selected(&fake, &mut rt, "charlie delta\n");
}

#[test]
fn a_double_tap_on_the_closed_phone_box_only_opens_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = with_draft(&fake, PHONE);
    let at = {
        let [x, y, w, h] = rect(&rt, "phone-shell");
        (x + w / 3.0, y + h / 2.0)
    };
    assert!(!has(&rt, "phone-controls"), "the card was already open");
    finger_tap_at(&mut rt, at);
    finger_tap_at(&mut rt, at);
    assert!(has(&rt, "phone-controls"), "the card did not open");
    assert_eq!(selected(&mut rt), "");
}

#[test]
fn a_double_click_in_the_mac_box_selects_a_word_that_stays_selected() {
    let fake = Arc::new(Fake::console());
    let mut rt = with_draft(&fake, WIDE);
    let at = word_on(&rt, 0);
    click_at(&mut rt, at, 2);
    stays_selected(&fake, &mut rt, "alpha");
}

#[test]
fn a_triple_click_in_the_mac_box_selects_a_paragraph_that_stays_selected() {
    let fake = Arc::new(Fake::console());
    let mut rt = with_draft(&fake, WIDE);
    let at = word_on(&rt, 1);
    click_at(&mut rt, at, 3);
    // With the line break that ends it, as macOS selects a paragraph.
    stays_selected(&fake, &mut rt, "charlie delta\n");
}
