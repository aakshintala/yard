//! How the app last ended, as the focus hook feeds it: the app's focus changes reach `ended`, so
//! an iPhone app made inactive by the app switcher leaves no `running` (t-1704).

use std::sync::Arc;

use rune::prefs::Prefs;

use super::{PHONE, runtime};
use crate::fixtures::Fake;

#[test]
fn the_focus_hook_tells_ended_when_the_app_goes_inactive_and_active_again() {
    let _alone = crate::ended::FOCUS_TESTS
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let mut rt = runtime(&Arc::new(Fake::console()), Prefs::memory(), PHONE);
    rt.window_focus(false);
    let (_, active) = crate::ended::presence();
    assert!(!active, "the focus hook did not reach ended");
    rt.window_focus(true);
    let (_, active) = crate::ended::presence();
    assert!(active, "the focus hook did not reach ended on return");
}
