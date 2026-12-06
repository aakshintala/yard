//! Each screen rendered with no window, from the console's fixtures, and compared with the
//! drawing kept in `screens/`. `UPDATE_SCREENS=1 cargo test` rewrites the kept drawings.

use std::sync::Arc;
use std::time::{Duration, Instant};

use rune::prefs::Prefs;
use rune::{Env, Runtime, TextEdit};

use crate::fixtures::Fake;
use crate::ui::{self, Read, Screen, State};

const PHONE: (f32, f32) = (390.0, 844.0);
const MAC: (f32, f32) = (1100.0, 720.0);
const KEPT: &str = "https://yard.example.ts.net";

fn runtime(fake: &Arc<Fake>, prefs: Prefs, size: (f32, f32)) -> Runtime<State> {
    let mut rt = ui::app(Arc::clone(fake) as _, prefs).headless_runtime(size, Env::new(false, 2.0));
    rt.frame(0.0);
    rt
}

fn kept(origin: &str) -> Prefs {
    let mut prefs = Prefs::memory();
    prefs.set("origin", origin).unwrap();
    prefs
}

/// Reads the state.
fn read<T: 'static>(rt: &mut Runtime<State>, f: impl FnOnce(&State) -> T) -> T {
    let mut out = None;
    rt.update(|st, _| out = Some(f(st)));
    out.unwrap()
}

/// Draws frames until `done` holds: a read runs off the UI thread and lands on a frame.
fn until(rt: &mut Runtime<State>, done: impl Fn(&State) -> bool) {
    let start = Instant::now();
    loop {
        rt.frame(1.0 / 60.0);
        if read(rt, &done) {
            rt.frame(1.0 / 60.0);
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "the read never landed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn field_settled(st: &State) -> bool {
    !matches!(&st.screen, Screen::Field(f) if f.checking)
}

fn home_settled(st: &State) -> bool {
    !matches!(&st.screen, Screen::Home(h) if matches!(h.read, Read::Loading))
}

fn type_address(rt: &mut Runtime<State>, typed: &str) {
    let typed = typed.to_owned();
    rt.update(move |st, _| {
        if let Screen::Field(f) = &mut st.screen {
            f.edit = TextEdit::new(typed);
        }
    });
    rt.frame(1.0 / 60.0);
}

fn texts(rt: &Runtime<State>) -> Vec<String> {
    rt.elements()
        .into_iter()
        .filter(|e| !e.exiting)
        .filter_map(|e| e.text)
        .filter(|t| !t.is_empty())
        .collect()
}

fn has(rt: &Runtime<State>, key: &str) -> bool {
    rt.find(key).is_some()
}

/// The drawing of a screen: each keyed element of the app and each text, with where it sits,
/// in tree order.
fn drawing(rt: &Runtime<State>) -> String {
    const KEYS: &[&str] = &[
        "field",
        "address",
        "connect",
        "field-error",
        "home",
        "home-origin",
        "home-loading",
        "needs-you",
        "home-error",
        "try-again",
        "change-address",
    ];
    let mut out = String::new();
    for e in rt.elements().into_iter().filter(|e| !e.exiting) {
        let key = e.key.as_deref().filter(|k| KEYS.contains(k));
        let text = e.text.as_deref().filter(|t| !t.is_empty());
        if key.is_none() && text.is_none() {
            continue;
        }
        let [x, y, w, h] = e.rect.map(f32::round);
        out += &format!(
            "{} {:?} {x} {y} {w} {h}",
            key.unwrap_or("-"),
            text.unwrap_or("")
        );
        if let Some(label) = &e.label {
            out += &format!(" label={label:?}");
        }
        out.push('\n');
    }
    out
}

fn compare(rt: &Runtime<State>, name: &str) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("screens")
        .join(format!("{name}.txt"));
    let now = drawing(rt);
    if std::env::var_os("UPDATE_SCREENS").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &now).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(&path).unwrap_or_else(|_| {
        panic!(
            "no kept drawing at {}; run with UPDATE_SCREENS=1",
            path.display()
        )
    });
    assert_eq!(now, kept, "{name} differs from {}", path.display());
}

#[test]
fn first_launch_shows_the_field() {
    for (size, name) in [(PHONE, "field-phone"), (MAC, "field-mac")] {
        let rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), size);
        assert!(has(&rt, "address") && has(&rt, "connect"));
        assert!(!has(&rt, "home"));
        compare(&rt, name);
    }
}

#[test]
fn a_good_origin_is_kept_and_home_shows() {
    let fake = Arc::new(Fake::console());
    for (size, name) in [(PHONE, "home-phone"), (MAC, "home-mac")] {
        let mut rt = runtime(&fake, Prefs::memory(), size);
        type_address(&mut rt, " Yard.example.ts.net/threads/4?x#y ");
        rt.click("connect");
        until(&mut rt, field_settled);
        assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));
        assert!(has(&rt, "home"), "{:?}", texts(&rt));
        assert!(texts(&rt).contains(&"Needs you: 3".to_owned()));
        compare(&rt, name);
    }
    assert!(
        fake.asked()
            .iter()
            .all(|url| url == "https://yard.example.ts.net/api/nav"),
        "{:?}",
        fake.asked()
    );
}

#[test]
fn http_is_refused_at_the_field() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, Prefs::memory(), PHONE);
    type_address(&mut rt, "http://yard.example.ts.net");
    rt.click("connect");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"The address must start with https".to_owned()));
    assert!(fake.asked().is_empty(), "nothing is fetched");
    assert_eq!(read(&mut rt, State::kept), None);
    compare(&rt, "field-http-phone");
}

#[test]
fn no_answer_stays_on_the_field() {
    let mut rt = runtime(&Arc::new(Fake::silent()), Prefs::memory(), PHONE);
    type_address(&mut rt, "yard.example.ts.net");
    rt.click("connect");
    until(&mut rt, field_settled);
    assert!(texts(&rt).contains(&format!("Could not reach Yard at {KEPT}")));
    assert!(
        texts(&rt).contains(&"yard.example.ts.net".to_owned()),
        "what was typed stays"
    );
    assert_eq!(read(&mut rt, State::kept), None);
    compare(&rt, "field-no-answer-phone");
}

#[test]
fn an_answer_that_is_not_yard_stays_on_the_field() {
    for fake in [
        Fake::answering(200, "<html></html>"),
        Fake::answering(404, "{}"),
    ] {
        let mut rt = runtime(&Arc::new(fake), Prefs::memory(), PHONE);
        type_address(&mut rt, "yard.example.ts.net");
        rt.click("connect");
        until(&mut rt, field_settled);
        assert!(texts(&rt).contains(&"That address did not answer as Yard".to_owned()));
        assert!(!has(&rt, "home"));
        assert_eq!(read(&mut rt, State::kept), None);
    }
}

#[test]
fn a_later_launch_goes_straight_to_home() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    assert!(has(&rt, "home") && has(&rt, "home-loading"));
    assert!(fake.asked().is_empty(), "no check before Home");
    rt.update(|st, _| ui::refresh(st));
    until(&mut rt, home_settled);
    assert!(has(&rt, "needs-you"));
}

#[test]
fn home_that_cannot_read_offers_try_again_and_change_address() {
    let fake = Arc::new(Fake::silent());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::refresh(st));
    until(&mut rt, home_settled);
    assert!(texts(&rt).contains(&format!("Could not reach Yard at {KEPT}")));
    compare(&rt, "home-failed-phone");

    fake.come_back();
    rt.click("try-again");
    until(&mut rt, home_settled);
    assert!(has(&rt, "needs-you"));
}

#[test]
fn a_changed_origin_that_fails_leaves_the_kept_one() {
    let fake = Arc::new(Fake::silent());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::refresh(st));
    until(&mut rt, home_settled);
    rt.click("change-address");
    rt.frame(1.0 / 60.0);
    assert!(
        texts(&rt).contains(&KEPT.to_owned()),
        "the field holds the kept origin"
    );

    type_address(&mut rt, "other.example.ts.net");
    rt.click("connect");
    until(&mut rt, field_settled);
    assert!(
        texts(&rt).contains(&"Could not reach Yard at https://other.example.ts.net".to_owned())
    );
    assert_eq!(read(&mut rt, State::kept).as_deref(), Some(KEPT));

    fake.come_back();
    rt.click("connect");
    until(&mut rt, field_settled);
    assert_eq!(
        read(&mut rt, State::kept).as_deref(),
        Some("https://other.example.ts.net")
    );
    assert!(has(&rt, "home"));
}

#[test]
fn an_answer_to_an_older_read_changes_nothing() {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime(&fake, kept(KEPT), PHONE);
    rt.update(|st, _| ui::refresh(st));
    // The field opens before the read lands: the read's answer must not touch it.
    rt.update(|st, _| ui::change_address(st));
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(has(&rt, "address") && !has(&rt, "home"));
}
