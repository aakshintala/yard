//! Checks of the shared headless test and drawing helpers.

use crate::fixtures::Fake;
use crate::ui_tests::*;
use rune::prefs::Prefs;
use std::sync::Arc;
use std::time::Duration;

#[test]
fn a_wait_that_times_out_says_how_long_it_waited_and_where() {
    let _alone = crate::ended::PANIC_TESTS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    let line = line!() + 2;
    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        until_within(&mut rt, Duration::from_millis(20), |_| false);
    }));
    let message = *caught.unwrap_err().downcast::<String>().unwrap();
    let rest = message
        .strip_prefix("the read never landed in ")
        .unwrap_or_else(|| panic!("unexpected message: {message}"));
    let (waited, at) = rest.split_once(" (waited at ").unwrap();
    let secs: f64 = waited
        .strip_suffix("ms")
        .map(|ms| ms.parse::<f64>().unwrap() / 1000.0)
        .or_else(|| waited.strip_suffix('s').map(|s| s.parse().unwrap()))
        .unwrap_or_else(|| panic!("no duration in: {message}"));
    assert!(secs >= 0.02, "waited {secs}s, less than the limit");
    assert!(
        at.starts_with(&format!("{}:{line}:", file!())),
        "caller location not named: {message}"
    );
}

#[test]
fn the_tests_measure_with_the_repo_fonts_alone() {
    let rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    assert_eq!(rt.font_families(), ("Inter", "IBM Plex Mono"));
    assert!(!rune::text::system_fonts_enabled());
}

#[test]
fn a_difference_names_its_first_line_only() {
    assert_eq!(first_difference("a\nb\n", "a\nb\n"), None);
    assert_eq!(
        first_difference("a\nb\nc\n", "a\nB\nC\n").as_deref(),
        Some("line 2:\n  kept: b\n  now:  B")
    );
    assert_eq!(
        first_difference("a\n", "a\nb\n").as_deref(),
        Some("line 2:\n  kept: (no line)\n  now:  b")
    );
}
