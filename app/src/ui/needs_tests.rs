use std::sync::Arc;

use rune::{GesturePhase, Runtime, TouchPhase, WheelEvent};
use serde_json::{Value, json};

use super::*;
use crate::client::Fetch;
use crate::fixtures::Fake;
use crate::fixtures::needs_you::NEEDS_YOU;
use crate::ui_tests::{
    KEPT, PHONE, WIDE, click, compare, has, home_settled, kept, read, rect, runtime, texts, until,
};

#[test]
fn pulling_inbox_starts_homes_read() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.hold_reads("/api/nav");
    let before = fake.asked().len();
    crate::ui_tests::pull_down(&mut rt);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
        if fake.blocked() > 0 {
            break;
        }
    }
    assert!(
        fake.blocked() > 0,
        "the gesture held its read within a few frames"
    );
    assert!(
        fake.asked().len() > before,
        "the gesture starts Home's combined read before its timer"
    );
    assert!(has(&rt, "inbox-pull-spinner"));
    rt.update(|_, tx| tx.scroll_to_instant("needs-list", 0.0, 0.0));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let asked = fake.asked().len();
    crate::ui_tests::pull_down(&mut rt);
    for _ in 0..10 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        fake.asked().len(),
        asked,
        "a second pull while busy starts no read"
    );
    assert!(
        has(&rt, "inbox-pull-spinner"),
        "the first read remains visibly busy"
    );
    fake.release_reads();
    until(&mut rt, |st| !home::pull_busy(st));
    assert!(!has(&rt, "inbox-pull-spinner"));

    let rows_before = texts(&rt);
    rt.update(|_, tx| tx.scroll_to_instant("needs-list", 0.0, 0.0));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let asked_before_failure = fake.asked().len();
    fake.fail_reads("/api/nav", Some(500));
    crate::ui_tests::pull_down(&mut rt);
    until(&mut rt, |st| !home::pull_busy(st));
    assert!(
        fake.asked().len() > asked_before_failure,
        "the failed pull issued a read"
    );
    assert!(!has(&rt, "inbox-pull-spinner"));
    assert_eq!(
        texts(&rt),
        rows_before,
        "a failed refresh keeps the Inbox content"
    );
}

const OK: &str = r#"{"ok":true,"text":"Dismissed 2 alerts","dismissed":2}"#;

/// The console's Needs you with two more alerts after 215, so Select has three to choose from.
fn three_alerts(fake: &Fake) {
    fake.serve("/api/needs-you", three().to_string());
}

fn three() -> Value {
    let mut needs: Value = serde_json::from_str(NEEDS_YOU).unwrap();
    let topics = needs["topics"].as_array_mut().unwrap();
    let alert = topics.iter().find(|t| t["id"] == 215).unwrap().clone();
    for (id, title) in [
        (216, "t-61 has waited 3 hours for a lane"),
        (217, "Fiber's main is red"),
    ] {
        let mut more = alert.clone();
        more["id"] = id.into();
        more["title"] = title.into();
        more["label"] = title.into();
        topics.push(more);
    }
    needs
}

/// The same list once yardd has taken topic 215.
fn without_215(fake: &Fake) {
    let mut list = three();
    list["topics"]
        .as_array_mut()
        .unwrap()
        .retain(|t| t["id"] != 215);
    fake.serve("/api/needs-you", list.to_string());
}

fn settled(st: &State) -> bool {
    home_settled(st) && dismissing_id(st).is_some()
}

/// Needs you: opened over Home on the phone; on the Mac, the main column Home's read draws.
fn needs(fake: &Arc<Fake>, size: (f32, f32)) -> Runtime<State> {
    three_alerts(fake);
    fake.set_token(KEPT, Some("tok".into()));
    let mut rt = runtime(fake, kept(KEPT), size);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    if size.0 < 900.0 {
        rt.update(|st, _| {
            let owed = st.screens.iter().find_map(|(_, s)| match s {
                Screen::Home(h) => match &h.read {
                    Read::Ready(l) => {
                        let needs = l.needs.clone()?;
                        Some((needs, l.nav.clone(), l.unread.clone()))
                    }
                    _ => None,
                },
                _ => None,
            });
            let (needs, nav, unread) = owed.unwrap();
            let mut screen = Needs::new(needs.topics, nav);
            screen.recorded = needs.recorded_answers;
            screen.unread = unread;
            super::super::open_place(st, Screen::Needs(screen));
        });
    } else {
        // The Mac opens the last place, General here: Needs you is opened from Inbox.
        until(&mut rt, |st| st.depth() > 1);
        rt.update(|st, _| home::open_needs(st));
    }
    until(&mut rt, settled);
    assert!(has(&rt, "needs-list"), "{:?}", texts(&rt));
    rt
}

fn sent(fake: &Fake) -> Vec<Value> {
    fake.written()
        .into_iter()
        .filter(|(_, url, _)| url.ends_with("/api/needs-you/dismiss"))
        .map(|(_, _, body)| serde_json::from_slice(&body).unwrap())
        .collect()
}

fn landed(rt: &mut Runtime<State>, fake: &Fake, n: usize) {
    let fake_sent = || sent(fake).len();
    until(rt, |st| {
        fake_sent() == n && dismissing_id(st).is_some_and(|_| !sending(st))
    });
}

fn sending(st: &State) -> bool {
    !st.dismissals.sending.is_empty()
}

fn open_row(st: &State) -> Option<u64> {
    st.screens.iter().find_map(|(_, s)| match s {
        Screen::Needs(n) => n.dismiss.swipe.open_row().map(|(id, _)| *id),
        _ => None,
    })
}

/// A finger drawn left across row `id`, far past the commit point: it dismisses the row.
fn swipe_left(rt: &mut Runtime<State>, id: u64) {
    let [x, y, w, h] = rect(rt, &format!("swipe-{id}"));
    let (from, at) = (x + w - 20.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, from, at, 0.0);
    for n in 1..=6 {
        rt.touch(
            1,
            TouchPhase::Moved,
            from - 30.0 * n as f32,
            at,
            0.05 * n as f64,
        );
        rt.frame(0.05);
    }
    rt.touch(1, TouchPhase::Ended, from - 180.0, at, 0.35);
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
}

/// A finger on row `id`: from near its right end, `moves` steps of (`dx`, `dy`) points, each `dt`
/// seconds apart, then lifted where the last step left it. The haptics heard before the finger
/// lifted and those heard in all, and the row swiped open just before it lifted.
fn finger(
    rt: &mut Runtime<State>,
    id: u64,
    moves: usize,
    step: (f32, f32),
    dt: f64,
) -> (usize, usize, Option<u64>) {
    let [x, y, w, h] = rect(rt, &format!("swipe-{id}"));
    let (x, y) = (x + w - 20.0, y + h / 2.0);
    drop(rt.take_haptics());
    rt.touch(1, TouchPhase::Started, x, y, 0.0);
    rt.frame(1.0 / 60.0);
    let mut at = (x, y);
    for i in 1..=moves {
        at = (x + step.0 * i as f32, y + step.1 * i as f32);
        rt.touch(1, TouchPhase::Moved, at.0, at.1, dt * i as f64);
        rt.frame(1.0 / 60.0);
    }
    let held = rt.take_haptics().len();
    let open = read(rt, open_row);
    rt.touch(1, TouchPhase::Ended, at.0, at.1, dt * moves as f64);
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    (held, held + rt.take_haptics().len(), open)
}

/// Two fingers drawn left on the Mac's trackpad over row 215: `moves` steps of `dx` points,
/// each `dt` seconds apart, then lifted. The haptics heard.
fn trackpad_left(rt: &mut Runtime<State>, moves: usize, dx: f32, dt: f64) -> usize {
    let [x, y, w, h] = rect(rt, "owed-215");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    let ev = |dx: f32, phase, t: f64| {
        WheelEvent::new(dx, 0.0)
            .at(x, y)
            .phase(phase)
            .precise(true)
            .time(Some(t))
    };
    drop(rt.take_haptics());
    rt.wheel_event(ev(0.0, GesturePhase::Began, 0.0));
    for i in 1..=moves {
        rt.wheel_event(ev(dx, GesturePhase::Moved, dt * i as f64));
    }
    rt.wheel_event(ev(0.0, GesturePhase::Ended, dt * moves as f64));
    rt.frame(0.0);
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    rt.take_haptics().len()
}

#[test]
fn a_row_carries_no_dismiss_and_an_alert_and_a_question_each_have_a_swipe() {
    let fake = Arc::new(Fake::console());
    let rt = needs(&fake, PHONE);
    assert!(has(&rt, "swipe-215") && has(&rt, "owed-215"));
    assert!(
        has(&rt, "swipe-2") && has(&rt, "swipe-1"),
        "a question swipes as an alert does"
    );
    assert!(!has(&rt, "dismiss-215") && !has(&rt, "dismiss-alerts"));
    assert!(has(&rt, "needs-select"));
}

/// t-1145 (D-1145-1): a swipe left past `SWIPE_COMMIT` dismisses the row in one motion, with the
/// haptic at that point; the row slides over Dismiss while the finger moves.
#[test]
fn a_swipe_left_past_the_commit_point_dismisses_the_row_alone() {
    use crate::ui::post_actions::SWIPE_COMMIT;
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.answer_writes(200, OK);
    // 1 point past it, slowly: about 50 points a second.
    let past = (SWIPE_COMMIT + 1.0) / 13.0;
    let (held, heard, open) = finger(&mut rt, 215, 13, (-past, 0.0), 0.1);
    assert_eq!((held, heard, open), (1, 1, Some(215)), "{:?}", texts(&rt));
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
    assert!(has(&rt, "dismissed-215") && !has(&rt, "swipe-215"));
    assert_eq!(read(&mut rt, open_row), None, "nothing is left open");
    // After a second the row leaves, though the list still holds it until yardd's next read.
    rt.frame(1.1);
    until(&mut rt, |st| !sending(st));
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "dismissed-215") && !has(&rt, "owed-215"),
        "{:?}",
        texts(&rt)
    );
}

/// F-5309: a swipe left on a question's row dismisses it alone, as on an alert's.
#[test]
fn a_swipe_left_on_a_question_dismisses_it_alone() {
    use crate::ui::post_actions::SWIPE_COMMIT;
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.answer_writes(200, OK);
    let past = (SWIPE_COMMIT + 1.0) / 13.0;
    let (held, heard, open) = finger(&mut rt, 2, 13, (-past, 0.0), 0.1);
    assert_eq!((held, heard, open), (1, 1, Some(2)), "{:?}", texts(&rt));
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [2]})]);
    assert!(
        has(&rt, "dismissed-2") && !has(&rt, "swipe-2"),
        "{:?}",
        texts(&rt)
    );
}

/// F-5309: Select chooses a question as it does an alert, and the one write names both.
#[test]
fn select_dismisses_a_question_with_an_alert_in_one_write() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    click(&mut rt, "needs-select");
    click(&mut rt, "select-2");
    click(&mut rt, "select-215");
    assert!(
        texts(&rt).contains(&"Dismiss 2".to_owned()),
        "{:?}",
        texts(&rt)
    );
    fake.answer_writes(200, OK);
    click(&mut rt, "dismiss-chosen");
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [2, 215]})]);
    assert!(has(&rt, "dismissed-2") && has(&rt, "dismissed-215"));
}

/// t-1145: a release short of the commit point springs back with nothing sent, as do a flick
/// under `SWIPE_FLICK_MIN`, a swipe right and a mostly vertical drag.
#[test]
fn a_short_swipe_left_springs_back_and_sends_nothing() {
    use crate::ui::post_actions::SWIPE_COMMIT;
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    let short = (SWIPE_COMMIT - 4.0) / 12.0;
    let (held, heard, open) = finger(&mut rt, 215, 12, (-short, 0.0), 0.1);
    assert_eq!(
        (held, heard, open),
        (0, 0, Some(215)),
        "it slid while the finger moved"
    );
    // 12 points in 10 milliseconds: quick, but too short.
    assert_eq!(finger(&mut rt, 215, 2, (-6.0, 0.0), 0.005).1, 0);
    // Right, quick and long.
    assert_eq!(finger(&mut rt, 215, 4, (20.0, 0.0), 0.01).1, 0);
    // Down and a little left: a scroll, never a dismissal.
    assert_eq!(finger(&mut rt, 215, 4, (-10.0, 30.0), 0.01).1, 0);
    rt.frame(1.0 / 60.0);
    assert_eq!(read(&mut rt, open_row), None, "the row sprang back");
    assert!(
        sent(&fake).is_empty() && has(&rt, "swipe-215"),
        "{:?}",
        texts(&rt)
    );
}

/// t-1145: a quick flick left of 20 points dismisses, with the haptic at the release.
#[test]
fn a_short_quick_flick_left_dismisses() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.answer_writes(200, OK);
    // 20 points in 20 milliseconds: 1,000 points a second.
    let (held, heard, _) = finger(&mut rt, 215, 2, (-10.0, 0.0), 0.01);
    assert_eq!((held, heard), (0, 1));
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
    assert!(has(&rt, "dismissed-215"), "{:?}", texts(&rt));
}

/// t-1145 (D-1145-1 (2)): the Mac's two-finger swipe commits when it ends, by the same test: past
/// the commit point or a flick; anything shorter springs back. A vertical scroll opens nothing.
#[test]
fn a_mac_trackpad_swipe_dismisses_by_the_same_test() {
    use crate::ui::post_actions::SWIPE_COMMIT;
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    // Short and slow: nothing sent, nothing left open.
    let short = (SWIPE_COMMIT - 4.0) / 6.0;
    assert_eq!(trackpad_left(&mut rt, 6, -short, 0.1), 0);
    assert_eq!(read(&mut rt, open_row), None);
    // 12 points quickly: under the flick's least travel.
    assert_eq!(trackpad_left(&mut rt, 2, -6.0, 0.005), 0);
    assert!(sent(&fake).is_empty());
    // Past the point, slowly: dismissed, with one haptic there.
    fake.answer_writes(200, OK);
    let past = (SWIPE_COMMIT + 1.0) / 13.0;
    assert_eq!(
        trackpad_left(&mut rt, 13, -past, 0.1),
        1,
        "{:?}",
        sent(&fake)
    );
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
    assert!(has(&rt, "dismissed-215"), "{:?}", texts(&rt));
    // A flick of 20 points on another row's gesture dismisses too.
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    fake.answer_writes(200, OK);
    assert_eq!(trackpad_left(&mut rt, 2, -10.0, 0.01), 1);
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
    // A vertical scroll over the row opens nothing and sends nothing.
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    let [x, y, w, h] = rect(&rt, "owed-215");
    let ev = |phase| {
        WheelEvent::new(0.0, -40.0)
            .at(x + w / 2.0, y + h / 2.0)
            .phase(phase)
            .precise(true)
    };
    rt.wheel_event(ev(GesturePhase::Began));
    rt.wheel_event(ev(GesturePhase::Ended));
    rt.frame(1.0 / 60.0);
    assert_eq!(read(&mut rt, open_row), None);
    assert!(sent(&fake).is_empty());
}

/// The opacity the hover × of row `id` is drawn at, or None with no × on screen.
fn x_opacity(rt: &Runtime<State>, id: u64) -> Option<f32> {
    crate::ui_tests::element(rt, &format!("dismiss-x-{id}")).map(|e| e.opacity)
}

fn hover(rt: &mut Runtime<State>, key: &str) {
    let [x, y, w, h] = rect(rt, key);
    rt.pointer_move(x + w / 2.0, y + h / 2.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
}

/// t-1159: on the Mac an alert's row draws an × while the pointer is over it; a click on it sends
/// one dismiss and the row leaves. A question's row draws one too; the iPhone draws none.
#[test]
fn on_the_mac_a_hovered_alert_shows_an_x_whose_click_dismisses_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    rt.pointer_move(1.0, 1.0);
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(x_opacity(&rt, 215), Some(0.0), "not drawn at rest");
    assert_eq!(
        x_opacity(&rt, 2),
        Some(0.0),
        "a question's × is not drawn at rest"
    );
    hover(&mut rt, "owed-2");
    assert_eq!(
        x_opacity(&rt, 215),
        Some(0.0),
        "another row's hover does not draw it"
    );
    assert_eq!(
        x_opacity(&rt, 2),
        Some(1.0),
        "a hovered question draws its ×"
    );
    let before = layout(&rt);
    hover(&mut rt, "owed-215");
    assert_eq!(
        x_opacity(&rt, 215),
        Some(1.0),
        "drawn while its row is hovered"
    );
    assert_eq!(layout(&rt), before, "the × showing moves nothing on screen");
    let x = crate::ui_tests::element(&rt, "dismiss-x-215").unwrap();
    hover(&mut rt, "dismiss-x-215");
    rt.frame(rt.help_delay);
    rt.frame(0.5);
    let tip = rt.help_tooltip().map(|(text, _)| text.to_owned());
    assert_eq!(
        tip.as_deref(),
        Some("Dismiss"),
        "the × has a Dismiss tooltip"
    );
    assert_eq!(
        x.accessible_name.as_deref().or(x.label.as_deref()),
        Some("Dismiss"),
        "{x:?}"
    );
    fake.answer_writes(200, OK);
    let [x, y, w, h] = x.visible;
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    rt.pointer_move(cx, cy);
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
    assert!(
        has(&rt, "dismissed-215") && !has(&rt, "owed-215"),
        "{:?}",
        texts(&rt)
    );
    let opened = read(&mut rt, |st| {
        st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Thread(_)))
    });
    assert!(!opened, "the click on the × does not open the row's thread");
    rt.frame(1.1);
    until(&mut rt, |st| !sending(st));
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "dismissed-215") && !has(&rt, "owed-215"),
        "the row leaves"
    );

    let fake = Arc::new(Fake::console());
    let mut phone = needs(&fake, PHONE);
    hover(&mut phone, "owed-215");
    assert_eq!(x_opacity(&phone, 215), None, "the iPhone draws no ×");
}

/// Every element on screen with the rectangle it shows: what a hover must leave as it was.
fn layout(rt: &Runtime<State>) -> Vec<(Option<String>, [f32; 4])> {
    crate::ui_tests::on_screen(rt)
        .into_iter()
        .map(|e| (e.key, e.visible))
        .collect()
}

/// t-1159: keyboard focus in an alert's row draws its ×, with the pointer far away.
#[test]
fn on_the_mac_keyboard_focus_in_an_alert_row_shows_its_x() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    rt.pointer_move(1.0, 1.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(x_opacity(&rt, 215), Some(0.0));
    let focused = |rt: &Runtime<State>| {
        crate::ui_tests::on_screen(rt)
            .into_iter()
            .find(|e| e.focused)
            .and_then(|e| e.key)
    };
    for _ in 0..40 {
        if matches!(focused(&rt).as_deref(), Some("owed-215" | "dismiss-x-215")) {
            break;
        }
        crate::ui_tests::press(&mut rt, rune::Key::Tab);
    }
    let at = focused(&rt);
    assert!(
        matches!(at.as_deref(), Some("owed-215" | "dismiss-x-215")),
        "{at:?}"
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(
        x_opacity(&rt, 215),
        Some(1.0),
        "focus in the row draws the ×"
    );
    assert_eq!(x_opacity(&rt, 216), Some(0.0), "and no other row's");
}

/// t-1159: a park takes an answer, so hovering it draws no ×; nor does Select's row, where a
/// click chooses the row.
#[test]
fn on_the_mac_a_park_and_a_selecting_row_draw_no_x() {
    let fake = Arc::new(Fake::console());
    let mut list = three();
    let park = list["topics"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|t| t["id"] == 216)
        .unwrap();
    park["kind"] = "park".into();
    park["ticket"] = "t-61".into();
    park["reason"] = "waiting".into();
    let mut rt = needs(&fake, WIDE);
    fake.serve("/api/needs-you", list.to_string());
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.frame(1.0 / 60.0);
    hover(&mut rt, "owed-park-t-61");
    assert_eq!(x_opacity(&rt, 216), None, "a hovered park draws no ×");
    assert_eq!(x_opacity(&rt, 215), Some(0.0));
    click(&mut rt, "needs-select");
    hover(&mut rt, "select-215");
    assert_eq!(
        x_opacity(&rt, 215),
        None,
        "a hovered row in Select draws no ×"
    );
}

/// F-5139: while the finger drags, "Dismiss" shows and the row has moved by the finger's travel.
#[test]
fn a_drag_shows_dismiss_and_the_row_follows_the_finger() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    let before = rect(&rt, "owed-215")[0];
    let [x, y, w, h] = rect(&rt, "swipe-215");
    let (from, at) = (x + w - 20.0, y + h / 2.0);
    rt.touch(1, TouchPhase::Started, from, at, 0.0);
    rt.frame(1.0 / 60.0);
    for n in 1..=3 {
        rt.touch(
            1,
            TouchPhase::Moved,
            from - 10.0 * n as f32,
            at,
            0.1 * n as f64,
        );
        rt.frame(0.1);
    }
    rt.settle_all();
    assert!(
        texts(&rt).contains(&"Dismiss".to_owned()),
        "{:?}",
        texts(&rt)
    );
    let moved = before - rect(&rt, "owed-215")[0];
    // The finger's 30 points, less the few the drag takes to start.
    assert!((20.0..=30.0).contains(&moved), "the row moved {moved}");
    rt.touch(1, TouchPhase::Ended, from - 30.0, at, 0.4);
    rt.settle_all();
    assert!(sent(&fake).is_empty());
}

/// F-5137, F-5150: a trackpad gesture delivered as one movement still slides, fires the haptic and
/// commits (or springs back) by the same test.
#[test]
fn a_trackpad_swipe_of_one_movement_counts() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    fake.answer_writes(200, OK);
    // 70 points in one movement: the haptic is heard at once, the dismissal on lifting.
    let heard = trackpad_left(&mut rt, 1, -70.0, 0.1);
    assert_eq!(heard, 1);
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
    // 30 points in one movement: a flick by its one frame, with the haptic on lifting.
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    fake.answer_writes(200, OK);
    assert_eq!(trackpad_left(&mut rt, 1, -30.0, 0.01), 1);
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake), [json!({"topics": [215]})]);
}

/// F-5138: a mostly vertical trackpad scroll that has some sideways travel dismisses nothing.
#[test]
fn a_diagonal_trackpad_scroll_dismisses_nothing() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, WIDE);
    let [x, y, w, h] = rect(&rt, "owed-215");
    let ev = |dx, dy, phase, t: f64| {
        WheelEvent::new(dx, dy)
            .at(x + w / 2.0, y + h / 2.0)
            .phase(phase)
            .precise(true)
            .time(Some(t))
    };
    rt.wheel_event(ev(0.0, 0.0, GesturePhase::Began, 0.0));
    rt.wheel_event(ev(-10.0, 0.0, GesturePhase::Moved, 0.1));
    rt.wheel_event(ev(-60.0, -300.0, GesturePhase::Moved, 0.2));
    rt.wheel_event(ev(0.0, 0.0, GesturePhase::Ended, 0.3));
    rt.frame(1.0 / 60.0);
    assert_eq!(read(&mut rt, open_row), None);
    assert!(sent(&fake).is_empty());
}

#[test]
fn a_refused_swipe_closes_and_says_so_under_the_title() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.answer_writes(400, r#"{"ok":false,"error":"topic 215 is not an alert"}"#);
    swipe_left(&mut rt, 215);
    landed(&mut rt, &fake, 1);
    assert_eq!(read(&mut rt, open_row), None);
    assert!(
        has(&rt, "row-line-215") && has(&rt, "swipe-215"),
        "{:?}",
        texts(&rt)
    );
    assert!(texts(&rt).iter().any(|t| t.starts_with("Not sent")));
}

/// Moves when the rows showing "Dismissed" leave to clock time `at`.
fn shown_until(rt: &mut Runtime<State>, at: f64) {
    rt.update(move |st, _| {
        st.dismissals.shown.iter_mut().for_each(|(_, t)| *t = at);
        sync(st);
    });
}

fn select_two(rt: &mut Runtime<State>) {
    click(rt, "needs-select");
    assert!(has(rt, "needs-done") && !has(rt, "needs-select"));
    assert!(has(rt, "select-215") && has(rt, "select-216") && has(rt, "select-217"));
    click(rt, "select-215");
    click(rt, "select-217");
}

#[test]
fn select_dismisses_the_chosen_rows_in_one_write() {
    // The Mac window is tall enough that no row runs on under Select's bar. A row there is
    // drawn with the bar's button in its pixels, whose most common shade differs with the host.
    let tall = (WIDE.0, 1100.0);
    for (size, name) in [(PHONE, "needs-select"), (tall, "needs-select-mac")] {
        let fake = Arc::new(Fake::console());
        let mut rt = needs(&fake, size);
        click(&mut rt, "needs-select");
        // A question has a circle as an alert does; only a park is inert.
        assert!(has(&rt, "select-2") && has(&rt, "select-1") && !has(&rt, "owed-2"));
        assert!(!has(&rt, "swipe-215"), "no swipe while selecting");
        assert!(
            has(&rt, "select-bar") && !has(&rt, "home-bar"),
            "the bar replaces the tabs"
        );
        assert!(
            has(&rt, "needs-list") && has(&rt, "needs-done"),
            "{:?}",
            texts(&rt)
        );
        click(&mut rt, "needs-done");
        select_two(&mut rt);
        assert!(texts(&rt).contains(&"Dismiss 2".to_owned()));
        compare(&mut rt, name);
        fake.answer_writes(200, OK);
        click(&mut rt, "dismiss-chosen");
        landed(&mut rt, &fake, 1);
        assert_eq!(sent(&fake), [json!({"topics": [215, 217]})]);
        assert!(has(&rt, "dismissed-215") && has(&rt, "dismissed-217"));
        assert!(has(&rt, "select-216"), "the mode lasts while they show");
        // The drawing waits on what animates, so the second is held while it draws.
        shown_until(&mut rt, f64::MAX);
        compare(&mut rt, &format!("{name}-dismissed"));
        assert!(has(&rt, "dismissed-215") && has(&rt, "needs-done"));
        shown_until(&mut rt, 0.0);
        rt.frame(1.0 / 60.0);
        until(&mut rt, |st| !sending(st));
        assert!(!has(&rt, "dismissed-215") && !has(&rt, "dismissed-217"));
        assert!(
            has(&rt, "needs-select") && has(&rt, "swipe-216"),
            "the mode ends"
        );
        assert!(!has(&rt, "select-bar"));
    }
}

#[test]
fn dismiss_is_disabled_with_none_chosen_and_select_all_chooses_every_alert_and_question() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    click(&mut rt, "needs-select");
    assert!(texts(&rt).contains(&"Dismiss".to_owned()));
    crate::ui_tests::tap(&mut rt, "dismiss-chosen");
    rt.frame(1.0 / 60.0);
    assert!(sent(&fake).is_empty(), "disabled with none chosen");
    click(&mut rt, "select-all");
    assert!(
        texts(&rt).contains(&"Dismiss 5".to_owned()),
        "three alerts and two questions"
    );
    click(&mut rt, "select-216");
    assert!(
        texts(&rt).contains(&"Dismiss 4".to_owned()),
        "a tap clears its circle"
    );
}

#[test]
fn a_refused_batch_keeps_the_mode_and_its_choice_to_retry() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    select_two(&mut rt);
    fake.answer_writes(400, r#"{"ok":false,"error":"topic 217 is not an alert"}"#);
    click(&mut rt, "dismiss-chosen");
    landed(&mut rt, &fake, 1);
    assert!(
        has(&rt, "select-line") && has(&rt, "needs-done"),
        "{:?}",
        texts(&rt)
    );
    assert!(texts(&rt).contains(&"Dismiss 2".to_owned()));
    fake.answer_writes(200, OK);
    click(&mut rt, "dismiss-chosen");
    landed(&mut rt, &fake, 2);
    assert_eq!(sent(&fake)[1], json!({"topics": [215, 217]}));
    assert!(!has(&rt, "select-line"));
}

/// Whether the Needs you screen's read lists topic `id`.
fn listed(st: &State, id: u64) -> bool {
    st.screens
        .iter()
        .any(|(_, s)| matches!(s, Screen::Needs(n) if n.owed.iter().any(|t| t.id == id)))
}

/// Waits until `n` dismissals have gone out, with their answers held or not.
fn out(rt: &mut Runtime<State>, fake: &Fake, n: usize) {
    until(rt, |_| sent(fake).len() == n);
}

fn said(rt: &Runtime<State>, words: &str) -> bool {
    texts(rt).iter().any(|t| t == words)
}

#[test]
fn a_swipe_reads_dismissing_while_out_and_a_second_tap_sends_nothing() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.hold_writes();
    swipe_left(&mut rt, 215);
    out(&mut rt, &fake, 1);
    assert!(said(&rt, "Dismissing\u{2026}"), "{:?}", texts(&rt));
    // Dismiss triggered again while the write is out sends nothing.
    rt.update(|st, _| dismiss(st, vec![215], false));
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "dismissed-215"),
        "Dismissed waits on yardd's answer"
    );
    assert_eq!(sent(&fake).len(), 1);
    fake.answer_writes(200, OK);
    fake.release_writes();
    landed(&mut rt, &fake, 1);
    assert_eq!(sent(&fake).len(), 1, "the second tap sent nothing");
    assert!(has(&rt, "dismissed-215"), "{:?}", texts(&rt));
}

#[test]
fn a_read_landing_while_a_swipe_is_out_keeps_the_row_until_its_dismissed_is_over() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.hold_writes();
    swipe_left(&mut rt, 215);
    out(&mut rt, &fake, 1);
    // yardd has taken it: the next read no longer lists 215.
    without_215(&fake);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, |st| !listed(st, 215));
    assert!(
        said(&rt, "Dismissing\u{2026}"),
        "the row stays while its write is out"
    );
    fake.answer_writes(200, OK);
    fake.release_writes();
    landed(&mut rt, &fake, 1);
    shown_until(&mut rt, f64::MAX);
    rt.frame(1.0 / 60.0);
    assert!(
        has(&rt, "dismissed-215"),
        "Dismissed shows for its second: {:?}",
        texts(&rt)
    );
    shown_until(&mut rt, 0.0);
    rt.frame(1.0 / 60.0);
    until(&mut rt, |st| !sending(st));
    assert!(!has(&rt, "dismissed-215") && !has(&rt, "owed-215"));
}

#[test]
fn a_batch_out_freezes_the_mode_and_its_choice_and_a_refusal_retries_all_of_it() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    select_two(&mut rt);
    fake.hold_writes();
    click(&mut rt, "dismiss-chosen");
    out(&mut rt, &fake, 1);
    assert!(said(&rt, "Dismissing\u{2026}"), "{:?}", texts(&rt));
    // Nothing changes the choice or ends the mode while the write is out, and no second goes.
    for key in [
        "select-217",
        "select-216",
        "select-all",
        "needs-done",
        "dismiss-chosen",
    ] {
        crate::ui_tests::tap(&mut rt, key);
        rt.frame(1.0 / 60.0);
    }
    assert!(has(&rt, "needs-done") && has(&rt, "select-bar"));
    assert_eq!(sent(&fake).len(), 1);
    fake.answer_writes(400, r#"{"ok":false,"error":"topic 217 is not an alert"}"#);
    fake.release_writes();
    landed(&mut rt, &fake, 1);
    assert!(
        has(&rt, "select-line") && has(&rt, "needs-done"),
        "{:?}",
        texts(&rt)
    );
    assert!(
        texts(&rt).contains(&"Dismiss 2".to_owned()),
        "{:?}",
        texts(&rt)
    );
    fake.answer_writes(200, OK);
    click(&mut rt, "dismiss-chosen");
    landed(&mut rt, &fake, 2);
    assert_eq!(sent(&fake)[1], json!({"topics": [215, 217]}));
}

#[test]
fn a_read_landing_while_a_batch_is_out_keeps_its_choice_for_a_retry() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    select_two(&mut rt);
    fake.hold_writes();
    click(&mut rt, "dismiss-chosen");
    out(&mut rt, &fake, 1);
    without_215(&fake);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, |st| !listed(st, 215));
    assert!(
        has(&rt, "select-215"),
        "the row stays while its write is out"
    );
    fake.answer_writes(400, r#"{"ok":false,"error":"down"}"#);
    fake.release_writes();
    landed(&mut rt, &fake, 1);
    // The refusal is not the row's end: a frame later it is still drawn, chosen and counted.
    rt.frame(1.0 / 60.0);
    assert!(
        has(&rt, "select-215") && said(&rt, "Dismiss 2"),
        "{:?}",
        texts(&rt)
    );
    fake.answer_writes(200, OK);
    click(&mut rt, "dismiss-chosen");
    landed(&mut rt, &fake, 2);
    assert_eq!(sent(&fake)[1], json!({"topics": [215, 217]}));
}

#[test]
fn a_failed_swipe_keeps_its_line_when_another_row_is_swiped_and_fails() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.answer_writes(400, r#"{"ok":false,"error":"topic is not an alert"}"#);
    swipe_left(&mut rt, 215);
    landed(&mut rt, &fake, 1);
    assert!(has(&rt, "row-line-215"));
    swipe_left(&mut rt, 216);
    landed(&mut rt, &fake, 2);
    assert!(
        has(&rt, "row-line-215") && has(&rt, "row-line-216"),
        "{:?}",
        texts(&rt)
    );
    // The next action on 215 clears its own line and no other.
    swipe_left(&mut rt, 215);
    landed(&mut rt, &fake, 3);
    assert!(has(&rt, "row-line-216"));
}

/// Back to Home and into Needs you again, as the phone's "<n> more" does.
fn leave_and_return(rt: &mut Runtime<State>) {
    rt.update(|st, _| super::super::back(st));
    rt.settle_all();
    rt.frame(1.0 / 60.0);
    until(rt, |st| {
        !st.screens
            .iter()
            .any(|(_, s)| matches!(s, Screen::Needs(_)))
    });
    rt.update(|st, _| home::open_needs(st));
    until(rt, settled);
    assert!(has(rt, "needs-list"), "{:?}", texts(rt));
}

#[test]
fn a_swipe_out_when_needs_you_is_left_and_opened_again_still_reads_dismissing_then_dismissed() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.hold_writes();
    swipe_left(&mut rt, 215);
    out(&mut rt, &fake, 1);
    leave_and_return(&mut rt);
    assert!(said(&rt, "Dismissing\u{2026}"), "{:?}", texts(&rt));
    // The new screen cannot send the same topic again.
    rt.update(|st, _| dismiss(st, vec![215], false));
    rt.frame(1.0 / 60.0);
    assert_eq!(sent(&fake).len(), 1);
    fake.answer_writes(200, OK);
    fake.release_writes();
    landed(&mut rt, &fake, 1);
    assert!(has(&rt, "dismissed-215"), "{:?}", texts(&rt));
    // It leaves after its second, and Home reads again.
    shown_until(&mut rt, 0.0);
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "dismissed-215") && !has(&rt, "owed-215"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn a_refusal_that_lands_after_needs_you_was_left_shows_under_the_row_when_opened_again() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.hold_writes();
    swipe_left(&mut rt, 215);
    out(&mut rt, &fake, 1);
    leave_and_return(&mut rt);
    fake.answer_writes(400, r#"{"ok":false,"error":"topic 215 is not an alert"}"#);
    fake.release_writes();
    landed(&mut rt, &fake, 1);
    assert!(
        has(&rt, "row-line-215") && has(&rt, "swipe-215"),
        "{:?}",
        texts(&rt)
    );
    assert!(texts(&rt).iter().any(|t| t.starts_with("Not sent")));
}

#[test]
fn a_second_swipe_keeps_the_first_row_showing_dismissed() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.answer_writes(200, OK);
    swipe_left(&mut rt, 215);
    landed(&mut rt, &fake, 1);
    // yardd's next read no longer lists 215, and its second has not run out.
    without_215(&fake);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, |st| !listed(st, 215));
    shown_until(&mut rt, f64::MAX);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "dismissed-215"), "{:?}", texts(&rt));
    swipe_left(&mut rt, 216);
    landed(&mut rt, &fake, 2);
    assert!(
        has(&rt, "dismissed-215") && has(&rt, "dismissed-216"),
        "{:?}",
        texts(&rt)
    );
}

#[test]
fn each_dismissed_row_leaves_after_its_own_second() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    fake.answer_writes(200, OK);
    swipe_left(&mut rt, 215);
    landed(&mut rt, &fake, 1);
    rt.frame(0.5);
    swipe_left(&mut rt, 216);
    landed(&mut rt, &fake, 2);
    // The first second is over, the second row's is not: it is woken for, not left on screen.
    rt.frame(0.7);
    assert!(
        !has(&rt, "dismissed-215") && has(&rt, "dismissed-216"),
        "{:?}",
        texts(&rt)
    );
    let wake = rt.next_wake().expect("the second row's end is waited for");
    assert!(wake.as_secs_f64() <= 0.35, "{wake:?}");
    rt.frame(0.4);
    assert!(!has(&rt, "dismissed-216"), "{:?}", texts(&rt));
}

#[test]
fn the_tick_that_ends_one_dismissed_second_asks_for_the_next() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    let now = read(&mut rt, |st| st.clock);
    // The frame's own tick ends 215's second; 216's is 130 ms off, sooner than any other wake.
    rt.update(move |st, _| {
        st.dismissals.shown = vec![(215, now), (216, now + 0.13)];
        sync(st);
    });
    rt.frame(1.0 / 60.0);
    let wake = rt.next_wake().expect("216's end is waited for");
    assert!(wake.as_millis() <= 130, "{wake:?}");
}

/// Inbox's count, "<n> need you, <m> unread", as the open screen draws it.
fn count_line(rt: &mut Runtime<State>) -> String {
    read(rt, |st| {
        st.screens
            .iter()
            .find_map(|(_, s)| match s {
                Screen::Needs(n) => Some(counted(
                    &n.owed,
                    &n.recorded,
                    n.unread.as_deref(),
                    &n.nav,
                    &n.dismiss,
                )),
                Screen::Home(h) => match &h.read {
                    Read::Ready(l) => {
                        let unread = l.unread.as_deref();
                        let needs = l.needs.as_ref()?;
                        Some(counted(
                            &needs.topics,
                            &needs.recorded_answers,
                            unread,
                            &l.nav,
                            &h.dismiss,
                        ))
                    }
                    _ => None,
                },
                _ => None,
            })
            .unwrap()
    })
}

#[test]
fn unread_lists_each_unread_thread_with_its_latest_post_and_writer() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    assert!(fake.asked().iter().any(|u| u.ends_with("/api/inbox")));
    assert!(has(&rt, "inbox-unread") && !has(&rt, "all-read"));
    for id in [50, 30, 10, 80] {
        assert!(has(&rt, &format!("unread-{id}")), "{id}: {:?}", texts(&rt));
    }
    let shown = texts(&rt);
    assert!(shown.contains(&"Replying to: Socket test fails on the box only".to_owned()));
    assert!(shown.contains(&"Found it: the runner keeps /run between jobs.".to_owned()));
    assert!(shown.contains(&"Only for the signed writes.".to_owned()));
    assert!(shown.contains(&"Surveyor".to_owned()));
    assert!(shown.contains(&"You".to_owned()));
    assert!(shown.contains(&"in #console".to_owned()));
    assert!(has(&rt, "unread-divider-50"));
    assert!(!has(&rt, "unread-divider-80"));
    // Five owed threads and the answer recorded in the owner's name.
    assert_eq!(count_line(&mut rt), "6 need you, 4 unread");
    assert!(shown.contains(&"6 need you, 4 unread".to_owned()));
    compare(&mut rt, "inbox-unread");
}

#[test]
fn unread_root_and_reply_choose_the_post_and_context() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/inbox",
        json!({"unread": [
            {"id": 501, "title": "Root title", "place": "General", "last_id": 501,
             "root_text": "Full root message", "last_at": 1796219000000i64,
             "last": {"by": "owner", "line": "Short root"}},
            {"id": 502, "title": "Channel subject", "place": "#console", "last_id": 503,
             "root_text": "Older root", "last_at": 1796219000000i64,
             "ticket": "t-123", "ticket_title": "A ticket",
             "last": {"by": "surveyor", "line": "A reply"}},
            {"id": 504, "title": "design", "place": "Direct", "direct_role": "design",
             "last_id": 505, "root_text": "Standing topic secret", "last_at": 1796219000000i64,
             "last": {"by": "design", "line": "Direct message"}}
        ]})
        .to_string(),
    );
    let rt = needs(&fake, PHONE);
    let shown = texts(&rt);
    for expected in [
        "Full root message",
        "A reply",
        "Replying to: Channel subject",
        "Direct message",
        "You",
        "in General",
        "Direct",
        "About t-123: A ticket",
    ] {
        assert!(
            shown.contains(&expected.to_owned()),
            "missing {expected}: {shown:?}"
        );
    }
    assert!(!shown.contains(&"Short root".to_owned()));
    assert!(!shown.contains(&"Older root".to_owned()));
    assert!(!shown.contains(&"Standing topic secret".to_owned()));
    assert!(
        !shown
            .iter()
            .any(|t| t == "Replying to: Root title" || t == "Replying to: design")
    );
    assert!(has(&rt, "unread-divider-501"));
    assert!(has(&rt, "unread-divider-502"));
    assert!(!has(&rt, "unread-divider-504"));
}

#[test]
fn unread_writer_picture_and_mark_share_the_row_action() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["reader"] = nav["roles"]["surveyor"].clone();
    nav["roles"]["reader"]["picture"] = json!("unread-test-picture");
    nav["roles"]["marker"] = nav["roles"]["surveyor"].clone();
    fake.serve("/api/nav", nav.to_string());
    let mut inbox: Value = serde_json::from_str(crate::fixtures::inbox::INBOX).unwrap();
    inbox["unread"][0]["last"]["by"] = json!("reader");
    inbox["unread"][1]["last"]["by"] = json!("marker");
    fake.serve("/api/inbox", inbox.to_string());
    let mut rt = needs(&fake, PHONE);
    super::super::mark::land("unread-test-picture", 1, 1, vec![255, 0, 0, 255]);
    rt.update(|st, _| st.text_size = 100);
    rt.frame(1.0 / 60.0);
    assert!(has(&rt, "picture-reader"));
    assert!(has(&rt, "mark-marker"));
    assert_eq!(&rect(&rt, "mark-marker")[2..], &[36.0, 36.0]);
    rt.update(|_, tx| tx.scroll_into_view_in("needs-list", "unread-50"));
    rt.frame(1.0 / 60.0);
    assert_eq!(&rect(&rt, "picture-reader")[2..], &[36.0, 36.0]);
    click(&mut rt, "picture-reader");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 50),
    );
}

#[test]
fn unread_draws_on_phone_and_mac_in_both_themes_and_at_narrow_width() {
    for (size, width, theme, mode) in [
        (PHONE, "phone", rune::ColorScheme::Light, "light"),
        (PHONE, "phone", rune::ColorScheme::Dark, "dark"),
        (WIDE, "mac", rune::ColorScheme::Light, "light"),
        (WIDE, "mac", rune::ColorScheme::Dark, "dark"),
        ((320.0, 568.0), "narrow", rune::ColorScheme::Light, "light"),
    ] {
        let fake = Arc::new(Fake::console());
        fake.serve(
            "/api/needs-you",
            r#"{"topics":[{"id":999,"title":"Hi","asked_by":"design","last_at":1796219000000}],"recorded_answers":[]}"#,
        );
        fake.set_token(KEPT, Some("tok".into()));
        let mut rt = runtime(&fake, kept(KEPT), size);
        rt.update(move |st, _| {
            st.theme = theme;
            home::refresh(st);
        });
        until(&mut rt, home_settled);
        rt.update(|st, _| home::open_needs(st));
        until(&mut rt, |st| matches!(st.top(), Screen::Needs(_)));
        assert!(has(&rt, "unread-50"));
        compare(&mut rt, &format!("unread-{width}-{mode}"));
    }
}

#[test]
fn unread_header_reflows_without_overlap_and_cuts_place_before_writer() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    nav["roles"]["surveyor"]["name"] = json!("Moderatelylongwriter");
    fake.serve("/api/nav", nav.to_string());
    let mut inbox: Value = serde_json::from_str(crate::fixtures::inbox::INBOX).unwrap();
    inbox["unread"][0]["place"] = json!("#an-extremely-long-channel-name-without-spaces");
    fake.serve("/api/inbox", inbox.to_string());
    for size in [(320.0, 568.0), PHONE] {
        let mut rt = needs(&fake, size);
        rt.update(|_, tx| tx.scroll_into_view_in("needs-list", "unread-50"));
        for _ in 0..3 {
            rt.frame(1.0 / 60.0);
        }
        let elements = rt.elements();
        let find = |s: &str| {
            elements
                .iter()
                .find(|e| {
                    e.rect[2] > 0.0 && e.path.contains("unread-50/") && e.text.as_deref() == Some(s)
                })
                .unwrap()
        };
        let name = find("Moderatelylongwriter");
        let place = find("in #an-extremely-long-channel-name-without-spaces");
        assert!(
            !name.text_cut,
            "the writer must fit before the place: {:?}",
            name.rect
        );
        assert!(
            place.text_cut || place.rect[2] < 1.0,
            "the long place must yield: {:?}",
            place.rect
        );
        drop(elements);
        rt.set_system_text_scale(3.0);
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        let elements = rt.elements();
        let find = |s: &str| {
            elements
                .iter()
                .find(|e| {
                    e.rect[2] > 0.0 && e.path.contains("unread-50/") && e.text.as_deref() == Some(s)
                })
                .unwrap()
        };
        let name = find("Moderatelylongwriter");
        let place = find("in #an-extremely-long-channel-name-without-spaces");
        let time = find("2 Dec 13:43");
        let row = rect(&rt, "unread-50");
        let picture = rect(&rt, "mark-surveyor");
        let boxes = [name, place, time];
        for e in boxes {
            let [x, y, w, h] = e.rect;
            assert!(
                x >= row[0] && x + w <= row[0] + row[2] + 0.5,
                "outside row: {:?}",
                e.rect
            );
            assert!(
                y >= row[1] && y + h <= row[1] + row[3] + 0.5,
                "outside row: {:?}",
                e.rect
            );
            let [tw, th] = e.text_size.unwrap();
            assert!(
                tw <= w + 0.5 && th <= h + 0.5,
                "text overflows its box: {:?} {:?}",
                e.rect,
                e.text_size
            );
            assert!(x >= picture[0] + picture[2] - 0.5, "text overlaps picture");
        }
        for (a, b) in [(name, place), (name, time), (place, time)] {
            let [x, y, w, h] = a.rect;
            let [bx, by, bw, bh] = b.rect;
            assert!(
                x + w <= bx + 0.5 || bx + bw <= x + 0.5 || y + h <= by + 0.5 || by + bh <= y + 0.5,
                "header elements overlap: {:?} {:?}",
                a.rect,
                b.rect
            );
        }
    }
    nav["roles"]["surveyor"]["name"] = json!("AnExceptionallyLongUnbrokenWriterNameThatCannotFit");
    fake.serve("/api/nav", nav.to_string());
    let mut rt = needs(&fake, (320.0, 568.0));
    rt.update(|_, tx| tx.scroll_into_view_in("needs-list", "unread-50"));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    let elements = rt.elements();
    let name = elements
        .iter()
        .find(|e| {
            e.rect[2] > 0.0
                && e.path.contains("unread-50/")
                && e.text.as_deref() == Some("AnExceptionallyLongUnbrokenWriterNameThatCannotFit")
        })
        .unwrap();
    let header = name.path.rsplit_once('/').unwrap().0;
    let place = elements
        .iter()
        .find(|e| {
            e.path.starts_with(header)
                && e.text.as_deref() == Some("in #an-extremely-long-channel-name-without-spaces")
        })
        .unwrap();
    let time = elements
        .iter()
        .find(|e| e.path.starts_with(header) && e.text.as_deref() == Some("2 Dec 13:43"))
        .unwrap();
    assert!(name.text_cut, "the writer must cut when even it cannot fit");
    assert!(
        place.rect[2] < 1.0,
        "the place must have yielded first: {:?}",
        place.rect
    );
    assert!(!time.text_cut, "the time is never cut");
}

#[test]
fn a_standing_topic_post_shows_direct_and_the_role_never_the_root_post() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/inbox",
        r#"{"needs": [], "unread": [{"id": 77, "kind": "thread",
          "title": "design", "place": "Direct", "work": null, "last_at": 1796219000000,
          "root_text": "", "direct_role": "design", "direct_thread": null,
          "last": {"by": "design", "line": "Filed t-1166: the Inbox row."}}]}"#,
    );
    let rt = needs(&fake, PHONE);
    let shown = texts(&rt);
    assert!(shown.contains(&"Direct".to_owned()), "{shown:?}");
    assert!(shown.contains(&"Design".to_owned()), "{shown:?}");
    assert!(
        !shown.iter().any(|t| t.contains("standing topic")),
        "{shown:?}"
    );
}

#[test]
fn a_standing_topic_row_reads_direct_the_role_and_its_newest_post_and_opens_the_conversation() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    let shown = texts(&rt);
    assert!(shown.contains(&"Direct".to_owned()), "{shown:?}");
    assert!(shown.contains(&"Design".to_owned()), "{shown:?}");
    assert!(
        shown.contains(&"Filed t-1166: the Inbox row.".to_owned()),
        "{shown:?}"
    );
    assert!(
        !shown.iter().any(|t| t.contains("standing topic")),
        "{shown:?}"
    );
    // Under the fixture's confirm card, the row starts below the phone's window.
    rt.update(|_, tx| tx.scroll_into_view_in("needs-list", "unread-80"));
    rt.frame(1.0 / 60.0);
    click(&mut rt, "unread-80");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.place == super::super::channel::Place::Role("design".into())),
    );
}

#[test]
fn a_thread_inside_a_direct_conversation_is_titled_by_its_headline_and_opens_it() {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/inbox",
        r#"{"needs": [], "unread": [{"id": 80, "kind": "note",
          "title": "design", "place": "Direct", "work": null, "last_at": 1796219000000,
          "last_id": 86, "root_text": "",
          "direct_role": "design", "direct_thread": {"id": 82, "title": "The Inbox row for a Direct reply"},
          "last": {"by": "design", "line": "Filed t-1166: the Inbox row."}}]}"#,
    );
    let mut rt = needs(&fake, PHONE);
    let shown = texts(&rt);
    assert!(shown.contains(&"Direct".to_owned()), "{shown:?}");
    assert!(
        shown.contains(&"Replying to: The Inbox row for a Direct reply".to_owned()),
        "{shown:?}"
    );
    assert!(shown.contains(&"Design".to_owned()), "{shown:?}");
    assert!(
        !shown.iter().any(|t| t.contains("standing topic")),
        "{shown:?}"
    );
    click(&mut rt, "unread-80");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 82),
    );
}

#[test]
fn a_standing_topic_in_needs_you_reads_direct_and_the_role_never_the_root_post() {
    // Needs you's row for a standing topic, which the server keeps out of Unread (t-1169).
    let fake = Arc::new(Fake::console());
    let mut needs_you = three();
    needs_you["topics"].as_array_mut().unwrap().push(serde_json::json!({
        "id": 77, "kind": "question", "title": "design", "label": "Which row first?", "asked_by": "design",
        "last_at": 1796219000000i64, "work": null, "last_id": 86,
        "direct_role": "design", "direct_thread": null}));
    let mut rt = needs(&fake, PHONE);
    fake.serve("/api/needs-you", needs_you.to_string());
    reread_home(&mut rt);
    let shown = texts(&rt);
    assert!(shown.contains(&"Design".to_owned()), "{shown:?}");
    assert!(shown.contains(&"Design in Direct".to_owned()), "{shown:?}");
    assert!(
        !shown.iter().any(|t| t.contains("standing topic")),
        "{shown:?}"
    );
    click(&mut rt, "owed-77");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Channel(c) if c.place == super::super::channel::Place::Role("design".into())),
    );
}

#[test]
fn a_standing_topics_row_opens_no_thread_menu() {
    let fake = Arc::new(Fake::console());
    let mut needs_you = three();
    needs_you["topics"].as_array_mut().unwrap().push(serde_json::json!({
        "id": 77, "kind": "question", "title": "design", "label": "Which row first?", "asked_by": "design",
        "last_at": 1796219000000i64, "work": null, "last_id": 86,
        "direct_role": "design", "direct_thread": null}));
    let mut rt = needs(&fake, WIDE);
    fake.serve("/api/needs-you", needs_you.to_string());
    reread_home(&mut rt);
    for (key, menu) in [("owed-77", false), ("owed-215", true)] {
        let [x, y, w, h] = rect(&rt, key);
        rt.secondary_down(x + w / 2.0, y + h / 2.0);
        rt.secondary_up(x + w / 2.0, y + h / 2.0);
        rt.frame(1.0 / 60.0);
        assert_eq!(has(&rt, "thread-move"), menu, "{key}");
    }
}

#[test]
fn pressing_an_unread_thread_opens_that_thread() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    click(&mut rt, "unread-50");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 50),
    );
}

#[test]
fn an_opened_unread_thread_is_told_seen_and_leaves_unread_at_the_next_read() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, PHONE);
    assert_eq!(count_line(&mut rt), "6 need you, 4 unread");
    click(&mut rt, "unread-50");
    until(
        &mut rt,
        |st| matches!(st.top(), Screen::Thread(t) if t.id == 50),
    );
    until(&mut rt, |_| {
        fake.written()
            .iter()
            .any(|(_, url, _)| url.ends_with("/topics/50/seen"))
    });
    // The console's next read no longer holds it.
    let mut inbox: Value = serde_json::from_str(crate::fixtures::inbox::INBOX).unwrap();
    inbox["unread"]
        .as_array_mut()
        .unwrap()
        .retain(|u| u["id"] != 50);
    fake.serve("/api/inbox", inbox.to_string());
    reread_home(&mut rt);
    rt.update(|st, _| super::super::back(st));
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "unread-50") && has(&rt, "unread-30"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(count_line(&mut rt), "6 need you, 3 unread");
}

#[test]
fn a_thread_in_both_reads_is_listed_once_in_needs_you_and_not_counted_unread() {
    // The two reads are separate; one may be the last kept. A thread in both stays in Needs you.
    let console = crate::ui_tests::Console::new(|url, body| {
        if url.ends_with("/api/inbox") {
            let mut more = body["unread"][0].clone();
            more["id"] = 215.into();
            body["unread"].as_array_mut().unwrap().push(more);
        }
    });
    let mut rt = over_console(&console);
    assert!(
        has(&rt, "owed-215") && !has(&rt, "unread-215"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(count_line(&mut rt).split(", ").last(), Some("4 unread"));
}

#[test]
fn unread_reads_all_read_with_none() {
    let fake = Arc::new(Fake::console());
    fake.serve("/api/inbox", r#"{"needs":[],"unread":[]}"#);
    let mut rt = needs(&fake, WIDE);
    assert!(
        has(&rt, "all-read") && !has(&rt, "unread-50"),
        "{:?}",
        texts(&rt)
    );
    assert!(texts(&rt).contains(&"All read.".to_owned()));
    assert_eq!(count_line(&mut rt), "6 need you, 0 unread");
}

/// The Mac over a console whose reads can be made to fail: Home's Inbox, once its lists land.
fn over_console(console: &Arc<crate::ui_tests::Console>) -> Runtime<State> {
    let size = WIDE;
    let mut rt = crate::ui_tests::headless(
        super::super::app(
            Arc::clone(console) as _,
            kept(KEPT),
            crate::ui_tests::device(size, crate::profile::Profile::None),
        ),
        size,
    );
    rt.frame(0.0);
    rt.update(|st, _| home::refresh(st));
    until(&mut rt, home_settled);
    rt.update(|st, _| home::open_needs(st));
    until(&mut rt, |st| matches!(st.top(), Screen::Needs(_)));
    rt
}

fn reread_home(rt: &mut Runtime<State>) {
    rt.update(|st, _| home::refresh(st));
    until(rt, home::settled);
    rt.frame(1.0 / 60.0);
}

#[test]
fn a_failed_first_inbox_read_is_not_all_read() {
    let console = crate::ui_tests::Console::new(crate::ui_tests::unedited);
    console.fail(&["/api/inbox"]);
    let mut rt = over_console(&console);
    assert!(has(&rt, "unread-unknown"), "{:?}", texts(&rt));
    assert!(!has(&rt, "all-read"));
    let line = count_line(&mut rt);
    assert!(!line.contains("unread"), "{line}");
}

#[test]
fn a_failed_inbox_refresh_keeps_the_last_unread_list() {
    let console = crate::ui_tests::Console::new(crate::ui_tests::unedited);
    let mut rt = over_console(&console);
    assert!(has(&rt, "unread-50"));
    let before = count_line(&mut rt);
    console.fail(&["/api/inbox"]);
    reread_home(&mut rt);
    assert!(has(&rt, "unread-50") && has(&rt, "unread-30") && !has(&rt, "all-read"));
    assert_eq!(count_line(&mut rt), before);
}

#[test]
fn the_head_counts_what_the_nav_says_needs_you_beyond_the_rows() {
    let console = crate::ui_tests::Console::new(|url, body| {
        if url.ends_with("/api/nav") {
            body["needs_you"] = 11.into();
        }
    });
    let mut rt = over_console(&console);
    assert!(
        count_line(&mut rt).starts_with("11 need you,"),
        "{}",
        count_line(&mut rt)
    );
}

#[test]
fn a_dismissed_thread_shows_in_unread_after_a_failed_needs_you_refresh() {
    let fake = Arc::new(Fake::console());
    let mut inbox: Value = serde_json::from_str(crate::fixtures::inbox::INBOX).unwrap();
    let mut more = inbox["unread"][0].clone();
    more["id"] = 215.into();
    inbox["unread"].as_array_mut().unwrap().push(more);
    fake.serve("/api/inbox", inbox.to_string());
    let mut rt = needs(&fake, PHONE);
    assert!(
        has(&rt, "owed-215") && !has(&rt, "unread-215"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(count_line(&mut rt).split(", ").last(), Some("4 unread"));
    fake.answer_writes(200, OK);
    swipe_left(&mut rt, 215);
    landed(&mut rt, &fake, 1);
    // The next Needs you read fails: the last one, which still holds 215, is kept.
    fake.serve("/api/needs-you", "not json");
    reread_home(&mut rt);
    // While the Dismissed notice shows, the thread is already back in Unread.
    assert!(
        has(&rt, "dismissed-215") && has(&rt, "unread-215"),
        "{:?}",
        texts(&rt)
    );
    assert_eq!(count_line(&mut rt).split(", ").last(), Some("5 unread"));
    rt.frame(1.1);
    until(&mut rt, |st| !sending(st));
    rt.frame(1.0 / 60.0);
    assert!(
        !has(&rt, "owed-215") && !has(&rt, "dismissed-215"),
        "{:?}",
        texts(&rt)
    );
    assert!(has(&rt, "unread-215"), "{:?}", texts(&rt));
    assert_eq!(count_line(&mut rt).split(", ").last(), Some("5 unread"));
}

#[test]
fn inbox_header_on_a_mac_card_is_52_points_tall() {
    let fake = Arc::new(Fake::console());
    let rt = needs(&fake, WIDE);
    let top = rect(&rt, "needs")[1];
    let (title, counts) = (rect(&rt, "inbox-title"), rect(&rt, "inbox-counts"));
    // The two lines are one column centred in the header: its middle is half the header down.
    let middle = (title[1] + counts[1] + counts[3]) / 2.0;
    let header = 2.0 * (middle - top);
    assert_eq!(
        header, 52.0,
        "the header is {header} points tall, not the card's 52"
    );
}

/// The header's hairline: drawn in the main card, its opacity following the list's scroll.
fn line(rt: &Runtime<State>) -> f32 {
    rt.elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("main-rule") && !e.exiting)
        .expect("the main card's line")
        .opacity
}

/// With no place open on the Mac, the main card draws Home's Inbox (`view_home`) with the card's
/// header, and its line follows the list's scroll as Inbox's own screen does.
#[test]
fn home_inbox_in_the_main_card_has_the_card_header_and_its_scrolled_line() {
    let fake = Arc::new(Fake::console());
    let mut rt = needs(&fake, (1200.0, 420.0));
    while read(&mut rt, |st| st.depth()) > 1 {
        rt.update(|st, _| super::super::back(st));
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
    }
    assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(_))));
    let top = rect(&rt, "needs")[1];
    let (title, counts) = (rect(&rt, "inbox-title"), rect(&rt, "inbox-counts"));
    assert_eq!(
        title[3].max(counts[3]) + 2.0 * (title[1] - top),
        52.0,
        "{title:?} {counts:?}"
    );
    assert!(
        counts[0] >= title[0] + title[2],
        "the count follows the title: {counts:?}"
    );
    let size = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("inbox-title"))
        .and_then(|e| e.text_style)
        .map(|s| s.size);
    assert_eq!(size, Some(17.0));
    assert_eq!(line(&rt), 0.0, "no line at the top");
    let list = rect(&rt, "needs-list");
    rt.wheel(list[0] + list[2] / 2.0, list[1] + 40.0, -60.0);
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(line(&rt), 1.0, "the line while scrolled");
}

/// Under 900 points and on the iPhone Inbox keeps its header: 48 tall, its title at the body's
/// size over the count, and no line under it.
#[test]
fn under_900_points_and_on_the_phone_inbox_keeps_its_header() {
    for size in [(899.0, 800.0), PHONE] {
        let mut rt = crate::ui_tests::home_ready(size);
        crate::ui_tests::inbox(&mut rt);
        let (title, counts) = (rect(&rt, "inbox-title"), rect(&rt, "inbox-counts"));
        assert!(
            counts[1] >= title[1] + title[3],
            "{size:?}: the count under the title"
        );
        let style = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("inbox-title"))
            .and_then(|e| e.text_style);
        assert_ne!(style.map(|s| s.size), Some(17.0), "{size:?}");
        assert!(!has(&rt, "main-rule") && !has(&rt, "main-card"), "{size:?}");
    }
}

/// With no place open, while Home's read is out or failed the main card still has Inbox's
/// header: the title at 17 and one quiet line, with its line under it kept off.
#[test]
fn home_inbox_keeps_its_card_header_while_home_loads_or_fails() {
    use crate::ui::home::Read;
    for failed in [false, true] {
        let mut rt = crate::ui_tests::home_ready((1200.0, 800.0));
        while read(&mut rt, |st| st.depth()) > 1 {
            rt.update(|st, _| super::super::back(st));
            for _ in 0..30 {
                rt.frame(1.0 / 60.0);
            }
        }
        rt.update(|st, _| {
            for (_, s) in st.screens.iter_mut() {
                if let Screen::Home(h) = s {
                    h.read = if failed { Read::Failed } else { Read::Loading };
                }
            }
        });
        for _ in 0..5 {
            rt.frame(1.0 / 60.0);
        }
        let wait = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("header-wait") && !e.exiting)
            .unwrap_or_else(|| panic!("no quiet line (failed {failed})"));
        assert_eq!(
            wait.text.as_deref(),
            Some(if failed {
                "Could not read it"
            } else {
                "Loading"
            })
        );
        let title = rect(&rt, "inbox-title");
        assert!(
            wait.rect[0] >= title[0] + title[2] - 0.5,
            "the line follows the title"
        );
        let size = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("inbox-title"))
            .and_then(|e| e.text_style)
            .map(|s| s.size);
        assert_eq!(size, Some(17.0));
        assert_eq!(rect(&rt, "main-rule")[1] - rect(&rt, "main-card")[1], 52.0);
        assert_eq!(line(&rt), 0.0);
    }
}

#[test]
fn inbox_and_needs_you_rows_read_with_the_display_name() {
    let fake = Arc::new(Fake::console());
    let mut nav: Value = serde_json::from_str(crate::fixtures::nav::NAV).unwrap();
    for (role, name) in [
        ("surveyor", "Theodolite"),
        ("flywheel", "Lantern"),
        ("design", "Night Owl"),
    ] {
        nav["roles"][role]["name"] = json!(name);
    }
    fake.serve("/api/nav", nav.to_string());
    let mut rt = needs(&fake, PHONE);
    rt.frame(1.0 / 60.0);
    let mut seen = texts(&rt);
    // The unread rows sit under the questions.
    rt.update(|_, tx| tx.scroll_to_instant("needs-list", 0.0, 10_000.0));
    for _ in 0..3 {
        rt.frame(1.0 / 60.0);
    }
    seen.extend(texts(&rt));
    for part in ["Theodolite in ", "Lantern in ", "Night Owl"] {
        assert!(seen.iter().any(|t| t.contains(part)), "{part}: {seen:?}");
    }
}

/// An Inbox row whose newest post is the root, with the given root text, and the height of its
/// preview.
fn root_preview(root: &str) -> (Vec<String>, f32) {
    let fake = Arc::new(Fake::console());
    fake.serve(
        "/api/inbox",
        json!({"unread": [
            {"id": 601, "title": "Root", "place": "General", "last_id": 601,
             "root_text": root, "last_at": 1796219000000i64,
             "last": {"by": "surveyor", "line": "Short"}}
        ]})
        .to_string(),
    );
    let rt = needs(&fake, PHONE);
    (texts(&rt), rect(&rt, "unread-latest-601")[3])
}

#[test]
fn a_markdown_root_reads_as_running_text_in_its_row() {
    let (shown, _) = root_preview("**Bold start.** More\n\nSecond paragraph");
    assert!(
        shown.contains(&"Bold start. More Second paragraph".to_owned()),
        "{shown:?}"
    );
    assert!(!shown.iter().any(|t| t.contains("**")), "{shown:?}");
}

#[test]
fn a_one_line_root_then_a_blank_line_and_a_paragraph_is_no_taller_than_one_paragraph() {
    let (_, split) = root_preview("One line.\n\nSecond paragraph");
    let (_, joined) = root_preview("One line. Second paragraph");
    assert!(split <= joined, "split {split} pt, joined {joined} pt");
}
