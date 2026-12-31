//! A press on the notification of a record that waits, with a thread open or kept in Needs you.

use super::*;

/// Too short for both cards, so D-132-1 is in view only once it is scrolled to: beside a thread,
/// under a thread that covers the main column, and on the phone.
const SHORT: [(f32, f32); 3] = [(1200.0, 420.0), (1000.0, 420.0), (PHONE.0, 420.0)];

const THREAD: u64 = 4120;

fn press_card(rt: &mut Runtime<State>) {
    rt.update(|st, _| {
        let press = Press {
            thread: None,
            question: None,
            confirm: Some("D-132-1".into()),
            device: None,
        };
        super::super::super::notify::pressed(st, press);
    });
}

fn open_thread(rt: &mut Runtime<State>) {
    rt.update(|st, _| super::super::super::thread::open(st, KEPT.into(), THREAD, String::new()));
    rt.frame(1.0 / 60.0);
    assert!(thread_open(rt));
}

fn thread_open(rt: &mut Runtime<State>) -> bool {
    read(rt, |st| {
        st.open()
            .any(|s| matches!(s, Screen::Thread(t) if t.id == THREAD))
    })
}

/// Needs you alone, with the whole of D-132-1's buttons in the window.
fn lands_on_card(rt: &mut Runtime<State>, size: (f32, f32)) {
    until(rt, |st| needs_settled(st) && st.confirms.reveal.is_none());
    rt.frame(1.0 / 60.0);
    assert!(
        read(rt, |st| matches!(st.top(), Screen::Recent(_))),
        "{size:?}: Needs you is not on top"
    );
    assert!(!thread_open(rt), "{size:?}: a thread is over the card");
    assert!(in_view(rt, size), "{size:?}: the card is not in view");
}

fn in_view(rt: &Runtime<State>, size: (f32, f32)) -> bool {
    has(rt, "confirm-D-132-1-yes") && {
        let [_, y, _, height] = rect(rt, "confirm-D-132-1-yes");
        y >= 0.0 && y + height <= size.1
    }
}

#[test]
fn a_press_with_a_thread_open_over_needs_you_lands_on_the_card() {
    for size in SHORT {
        let fake = Arc::new(Fake::console());
        serve_waiting(&fake, &BOTH);
        let rt = &mut needs_with_two(&fake, size);
        assert!(!in_view(rt, size), "{size:?}: in view with no scroll");
        open_thread(rt);
        press_card(rt);
        lands_on_card(rt, size);
        // From 900 points the thread was kept, and choosing Needs you again opens it.
        if size.0 >= 900.0 {
            rt.update(|st, _| super::super::super::recent::open_needs(st));
            rt.frame(1.0 / 60.0);
            assert!(thread_open(rt), "{size:?}: the thread was lost");
        }
    }
}

#[test]
fn a_press_from_another_place_does_not_reopen_the_thread_needs_you_kept() {
    for size in SHORT {
        // System, and Recent itself on another filter.
        let elsewhere: [fn(&mut State); 2] = [
            super::super::super::system::open,
            super::super::super::recent::open,
        ];
        for open in elsewhere {
            let fake = Arc::new(Fake::console());
            serve_waiting(&fake, &BOTH);
            let rt = &mut needs_with_two(&fake, size);
            open_thread(rt);
            rt.update(move |st, _| open(st));
            rt.frame(1.0 / 60.0);
            press_card(rt);
            lands_on_card(rt, size);
        }
    }
}

/// The card comes with the read the press starts: a thread the owner opens before it lands stays.
#[test]
fn a_thread_opened_before_the_card_is_read_ends_the_wait_for_it() {
    let fake = Arc::new(Fake::console());
    serve_waiting(&fake, &["D-131-1"]);
    let rt = &mut needs_with_two(&fake, WIDE);
    serve_waiting(&fake, &BOTH);
    fake.hold_reads("/api/needs-you");
    press_card(rt);
    rt.frame(1.0 / 60.0);
    assert!(read(rt, wanted));
    open_thread(rt);
    fake.release_reads();
    until(rt, needs_settled);
    rt.frame(1.0 / 60.0);
    assert!(has(rt, "confirm-D-132-1"));
    assert!(thread_open(rt) && !read(rt, wanted));
}
