//! Notifications on this device (app.md, Notifications): the permission the system holds, the
//! push address sent to the console and taken back, and a press on a notification, which opens
//! its thread. The system calls are `platform::notify`'s; the badge is `mac::badge`'s, from the
//! Needs you count.
//!
//! At launch the app reads the permission. Allowed, it asks for its address and sends it each
//! time one comes (the console keeps one device per address). Off, it sends none and takes back
//! the one it kept, so a device turned off in system settings stops getting them. The system
//! shows its prompt once, from "Turn on notifications"; after a refusal only "Open settings"
//! turns them on.

use rune::{AppHandle, Tx};
use serde::{Deserialize, Serialize};

use super::{Screen, State};
use crate::client::picture::WriteError;
use crate::client::push;
use crate::platform::notify::{self as system, Allowed};

/// Where the device the console keeps for this one is remembered: `{origin, id}`.
const KEPT: &str = "push-device";

/// The line once the console keeps this device, as `yardd` words it.
pub const ON: &str = "Notifications are on for this device";

/// What the Notifications screen shows of this device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// The system's permission; `None` until it is read.
    pub allowed: Option<Allowed>,
    /// The system's prompt is up.
    pub asking: bool,
    /// Why the Mac can not get its push address: Rune's delegate can not take the two methods.
    pub broken: Option<String>,
    /// [`ON`], or why the address was not sent.
    pub line: Option<String>,
}

/// The device the console keeps for this one.
#[derive(Serialize, Deserialize)]
struct Kept {
    origin: String,
    id: u64,
}

/// At launch: checks the Mac's delegate and reads the permission.
pub(super) fn start(st: &mut State) {
    if let Err(why) = system::check() {
        eprintln!("yard-app: notifications: {why}");
        st.notify.broken = Some(why);
    }
    let handle = st.handle.clone();
    system::permission(move |a| land(handle, a));
}

/// "Turn on notifications": the system's prompt, shown once.
pub(super) fn ask(st: &mut State) {
    if st.notify.asking {
        return;
    }
    st.notify.asking = true;
    sync(st);
    let handle = st.handle.clone();
    system::ask(move |a| land(handle, a));
}

/// "Open settings": the system's notification settings for the app.
pub(super) fn open_settings(_: &mut State) {
    system::open_settings();
}

fn land(handle: Option<AppHandle<State>>, a: Allowed) {
    if let Some(handle) = handle {
        handle.update(move |st, tx| allowed(st, a, tx));
    }
}

fn allowed(st: &mut State, a: Allowed, tx: &mut Tx) {
    st.notify.asking = false;
    st.notify.allowed = Some(a);
    match a {
        Allowed::Yes => register(st, tx),
        Allowed::Off => forget(st),
        Allowed::NotAsked | Allowed::Unavailable => {}
    }
    sync(st);
}

/// Asks the system for the push address: through Rune on the iPhone, through the methods added to
/// Rune's delegate on the Mac. Either way it comes to [`token`].
fn register(st: &mut State, tx: &mut Tx) {
    tx.register_remote_notifications();
    if !cfg!(target_os = "macos") || st.notify.broken.is_some() {
        return;
    }
    let handle = st.handle.clone();
    let got = move |t: Result<Vec<u8>, String>| {
        if let Some(handle) = &handle {
            handle.update(move |st, _| token(st, t));
        }
    };
    if let Err(why) = system::register_mac(got) {
        eprintln!("yard-app: notifications: {why}");
        st.notify.broken = Some(why);
    }
}

/// The push address, or why the system gave none: sent to the console under this device's label.
pub(super) fn token(st: &mut State, got: Result<Vec<u8>, String>) {
    let token = match got {
        Ok(t) if !t.is_empty() => system::hex(&t),
        Ok(_) => return,
        Err(why) => {
            st.notify.line = Some(format!("Not sent: {why}"));
            sync(st);
            return;
        }
    };
    if st.notify.allowed != Some(Allowed::Yes) {
        return;
    }
    let Some(origin) = st.kept() else {
        return;
    };
    let label = system::label();
    let to = origin.clone();
    super::run(
        st,
        move |fetch| push::subscribe(fetch, &to, &token, &label),
        move |st, got, _| sent(st, origin, got),
    );
}

fn sent(st: &mut State, origin: String, got: Result<Option<u64>, WriteError>) {
    st.notify.line = Some(match got {
        Ok(id) => {
            if let Some(id) = id {
                let _ = st.prefs.set(KEPT, &Kept { origin, id });
            }
            ON.into()
        }
        Err(e) => e.line(),
    });
    sync(st);
}

/// Off in system settings: the device the console keeps for this one is taken back. Kept for the
/// next launch while the console can not be reached or wants a sign-in.
fn forget(st: &mut State) {
    let Some(kept) = st.prefs.get::<Kept>(KEPT) else {
        return;
    };
    super::run(
        st,
        move |fetch| push::remove(fetch, &kept.origin, kept.id),
        |st, got, _| {
            if !matches!(got, Err(WriteError::NoAnswer | WriteError::SignIn)) {
                let _ = st.prefs.remove(KEPT);
            }
        },
    );
}

/// A press on a notification: its thread, or Home when it names none.
pub(super) fn pressed(st: &mut State, thread: Option<u64>) {
    system::to_front();
    match (thread, st.kept()) {
        (Some(id), Some(origin)) => super::thread::open(st, origin, id, String::new()),
        _ => super::home::go_home(st),
    }
}

/// Gives every open Notifications screen the status.
fn sync(st: &mut State) {
    let status = st.notify.clone();
    for (_, screen) in &mut st.screens {
        if let Screen::Notifications(n) = screen {
            n.status = status.clone();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::platform::notify::{answer, set_permission, settings_opened};
    use crate::ui::settings::tests::{click, reach, settings};
    use crate::ui_tests::{KEPT as ORIGIN, compare, has, read, texts, until};

    fn push_on(fake: &Fake) {
        fake.serve(
            "/api/push",
            r#"{"app_off":null,"app_key_refused":false,"devices":[]}"#,
        );
    }

    fn sheet(fake: &Arc<Fake>) -> Runtime<State> {
        let mut rt = settings(fake);
        reach(&mut rt, "settings-notifications");
        click(&mut rt, "settings-notifications");
        assert!(has(&rt, "notifications"), "{:?}", texts(&rt));
        rt
    }

    #[test]
    fn turn_on_asks_once_and_sends_the_address_under_the_device_name() {
        set_permission(Allowed::NotAsked);
        answer(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(
            200,
            r#"{"ok":true,"id":7,"text":"Notifications are on for this device"}"#,
        );
        let mut rt = sheet(&fake);
        assert!(texts(&rt).contains(&"Turn on notifications".to_owned()));
        compare(&mut rt, "notifications-turn-on-phone");
        click(&mut rt, "notifications-turn-on");
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0x0a, 0xff])));
        until(&mut rt, |st| st.notify.line.is_some());
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].0, Method::Json);
        assert_eq!(written[0].1, format!("{ORIGIN}/api/push/subscriptions"));
        let body: serde_json::Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(body["token"], "0aff");
        assert_eq!(body["label"], "The owner's iPhone");
        assert_eq!(body["kind"], "apns");
        assert!(texts(&rt).contains(&ON.to_owned()), "{:?}", texts(&rt));
        assert!(!texts(&rt).contains(&"Turn on notifications".to_owned()));
        let kept = read(&mut rt, |st| {
            st.prefs.get::<Kept>(KEPT).map(|k| (k.origin, k.id))
        });
        assert_eq!(kept, Some((ORIGIN.to_owned(), 7)));
    }

    #[test]
    fn off_in_system_settings_says_so_and_opens_them() {
        set_permission(Allowed::NotAsked);
        answer(Allowed::Off);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = sheet(&fake);
        click(&mut rt, "notifications-turn-on");
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Off));
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        assert!(
            shown.contains(&"Notifications are off in system settings".to_owned()),
            "{shown:?}"
        );
        assert!(
            !shown.contains(&"Turn on notifications".to_owned()),
            "no re-ask: {shown:?}"
        );
        compare(&mut rt, "notifications-system-off-phone");
        let before = settings_opened();
        click(&mut rt, "notifications-settings");
        assert_eq!(settings_opened(), before + 1);
        rt.update(|st, _| token(st, Ok(vec![1, 2])));
        rt.frame(1.0 / 60.0);
        assert!(fake.written().is_empty(), "no address while off");
    }

    #[test]
    fn a_launch_that_reads_off_takes_back_the_kept_device() {
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        set_permission(Allowed::Off);
        rt.update(|st, _| {
            let _ = st.prefs.set(
                KEPT,
                &Kept {
                    origin: ORIGIN.into(),
                    id: 7,
                },
            );
            start(st);
        });
        until(&mut rt, |st| st.prefs.get::<Kept>(KEPT).is_none());
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].0, Method::Delete);
        assert_eq!(written[0].1, format!("{ORIGIN}/api/push/subscriptions/7"));
    }

    #[test]
    fn a_press_opens_its_thread_or_home() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        rt.update(|st, _| pressed(st, Some(10)));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 10),
        );
        rt.update(|st, _| pressed(st, None));
        until(&mut rt, |st| matches!(st.top(), Screen::Home(_)));
    }
}
