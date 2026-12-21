//! About and the profile-expiry warning, with their local setup and clock.

use std::sync::Arc;

use rune::Runtime;

use crate::bundle::Info;
use crate::fixtures::Fake;
use crate::profile::Profile;
use crate::ui::{self, Device, State};
use crate::ui_tests::*;

/// Home, read and settled, on `size` with `profile`.
fn home_with(profile: Profile, size: (f32, f32)) -> Runtime<State> {
    let fake = Arc::new(Fake::console());
    let mut rt = runtime_with(&fake, kept(KEPT), device(size, profile), size);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_and_beside_settled(size.0));
    rt
}

fn version_line() -> String {
    "Version 7.8.9".to_owned()
}

fn commit_line() -> String {
    "Commit abc123def456".to_owned()
}

/// Opens About from the app's version at the foot of Settings.
fn about_from_settings(rt: &mut Runtime<State>) {
    settings_open(rt);
    tap(rt, "settings-version");
    rt.frame(1.0 / 60.0);
}

#[test]
fn about_opens_from_the_version_at_the_foot_of_settings_and_not_from_home() {
    let mut rt = home_with(Profile::Ends(NOW + 200 * DAY), PHONE);
    assert!(
        !texts(&rt).contains(&"About".to_owned()),
        "no About row on Home"
    );
    about_from_settings(&mut rt);
    let shown = texts(&rt);
    assert!(shown.contains(&version_line()), "{shown:?}");
    assert!(shown.contains(&commit_line()), "{shown:?}");
    assert!(
        shown.contains(&"Profile ends on 20 Jun 2027".to_owned()),
        "{shown:?}"
    );
    compare(&mut rt, "about-phone");
}

#[test]
fn on_the_mac_about_opens_from_the_menu_not_from_home() {
    let mut rt = home_with(Profile::Ends(NOW + 200 * DAY), MAC);
    // The menu item's action.
    rt.update(|st, _| ui::open_about(st));
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&version_line()));
    compare(&mut rt, "about-mac");
}

#[test]
fn with_no_profile_about_leaves_the_line_out_and_home_does_not_warn() {
    let mut rt = home_with(Profile::None, PHONE);
    assert!(!has(&rt, "profile-warning"));
    about_from_settings(&mut rt);
    assert!(texts(&rt).contains(&version_line()));
    assert!(!has(&rt, "about-profile"));
}

#[test]
fn a_profile_that_cannot_be_read_says_so_and_home_does_not_warn() {
    let mut rt = home_with(Profile::Unreadable, PHONE);
    assert!(!has(&rt, "profile-warning"));
    about_from_settings(&mut rt);
    assert!(texts(&rt).contains(&"Profile: could not be read".to_owned()));
}

#[test]
fn home_warns_from_fourteen_days_before_the_profile_ends() {
    let rt = home_with(Profile::Ends(NOW + 15 * DAY), PHONE);
    assert!(!has(&rt, "profile-warning"));

    let mut rt = home_with(Profile::Ends(NOW + 14 * DAY), PHONE);
    assert!(texts(&rt).contains(&"Profile ends in 14 days".to_owned()));
    compare(&mut rt, "home-profile-ends-phone");
    let mut rt = home_with(Profile::Ends(NOW + 3 * DAY), MAC);
    assert!(texts(&rt).contains(&"Profile ends in 3 days".to_owned()));
    compare(&mut rt, "home-profile-ends-mac");

    let rt = home_with(Profile::Ends(NOW - 2 * DAY), PHONE);
    assert!(texts(&rt).contains(&"Profile ended on 30 Nov 2026".to_owned()));
}

#[test]
fn a_press_on_the_warning_opens_about() {
    let mut rt = home_with(Profile::Ends(NOW + DAY), PHONE);
    assert!(texts(&rt).contains(&"Profile ends tomorrow".to_owned()));
    tap(&mut rt, "profile-warning");
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Profile ends on 3 Dec 2026".to_owned()));
}

static CLOCK: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(NOW);

#[test]
fn an_open_home_follows_the_clock_when_it_is_drawn_again() {
    let fake = Arc::new(Fake::console());
    let device = Device {
        info: Info::unbundled(),
        now: || CLOCK.load(std::sync::atomic::Ordering::SeqCst),
        ..device(PHONE, Profile::Ends(NOW + 15 * DAY))
    };
    let mut rt = runtime_with(&fake, kept(KEPT), device, PHONE);
    rt.update(|st, _| ui::home::refresh(st));
    until(&mut rt, home_settled);
    assert!(!has(&rt, "profile-warning"));
    CLOCK.store(NOW + DAY, std::sync::atomic::Ordering::SeqCst);
    // What the periodic tick does: an update that changes nothing but draws again.
    rt.update(|_, _| {});
    rt.frame(1.0 / 60.0);
    assert!(texts(&rt).contains(&"Profile ends in 14 days".to_owned()));
}
