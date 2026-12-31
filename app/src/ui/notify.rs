//! Notifications on this device (app.md, Notifications): the permission the system holds, the
//! push address sent to the console and taken back, and a press on a notification, which opens
//! its thread. The system calls are `platform::notify`'s; the badge is `mac::badge`'s, from the
//! Needs you count.
//!
//! Once the saved session is back (`signin::restore`, at launch and when the address changes) the
//! app reads the permission. Allowed, it asks for its address and sends it each time one comes
//! (the console keeps one device per address); the address is kept for the run, so an address
//! entered later is sent too. Off, it sends none and takes back the device it kept, until the
//! console says it is gone, so a device turned off in system settings stops getting them. The
//! system shows its prompt once, from "Turn on notifications"; after a refusal only "Open
//! settings" turns them on. An id that can not be saved is taken back at once, since no later
//! launch could, and the sheet does not say on. The app comes back to the front: it reads the
//! permission again, so what the owner changed in system settings takes effect at once. Every
//! device the console keeps for this one is remembered, not only the last: a new address or a new
//! console takes the earlier ones back, and one the console can not be reached for stays kept until
//! it is, save that a console no longer in use is given up on [`GIVE_UP_MS`] after the first try
//! that failed: it may be gone for good. Such a console is asked each time the permission is read,
//! whether or not anything is subscribed. A pin without Rune's Mac hook makes the Mac wait for its address (`platform::notify::WAITS`).

use rune::prefs::{FromPrefsValue, ToPrefsValue};
use rune::rune_json::Value;
use rune::{AppHandle, Tx};

use super::{Screen, State};
use crate::client::picture::WriteError;
use crate::client::push;
use crate::platform::notify::{self as system, Allowed, Press};
use crate::profile::now_ms;

/// Where the devices the console keeps for this one are remembered: a list of `{origin, id}`, with
/// when its removal first failed once it has.
const KEPT: &str = "push-devices";

/// How long after the first failed try the app forgets a device of a console no longer in use.
const GIVE_UP_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Where the label the owner gave this device is kept.
const LABEL: &str = "push-label";

/// The line once the console keeps this device, as `yardd` words it.
pub(crate) const ON: &str = "Notifications are on for this device";

/// What the Notifications screen shows of this device.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Status {
    /// The system's permission; `None` until it is read.
    pub(crate) allowed: Option<Allowed>,
    /// The system's prompt is up.
    pub(crate) asking: bool,
    /// The Mac, which waits on Rune for its push address.
    pub(crate) waits: bool,
    /// The push address the system gave, in hex.
    pub(crate) token: Option<String>,
    /// [`ON`], or why the address was not sent.
    pub(crate) line: Option<String>,
    /// Test only: how many removals the console has answered, whatever it said.
    #[cfg(test)]
    pub(crate) removals: u32,
}

/// A device the console keeps for this one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Kept {
    origin: String,
    id: u64,
    /// When its removal first failed while its console was not the one in use, in milliseconds
    /// since 1970 UTC.
    failed: Option<i64>,
}

impl Kept {
    /// Whether `other` is the same registration, however its removal has gone.
    fn is(&self, other: &Kept) -> bool {
        self.origin == other.origin && self.id == other.id
    }
}

/// Kept as `[origin, id]`, or `[origin, id, failed]`: Rune's preferences take typed values, not
/// serde's.
impl ToPrefsValue for Kept {
    fn to_prefs_value(&self) -> Result<Value, String> {
        match self.failed {
            None => (self.origin.as_str(), self.id).to_prefs_value(),
            Some(at) => (self.origin.as_str(), self.id, at).to_prefs_value(),
        }
    }
}

impl FromPrefsValue for Kept {
    fn from_prefs_value(value: &Value) -> Option<Self> {
        let (origin, id, failed) = match <(String, u64)>::from_prefs_value(value) {
            Some((origin, id)) => (origin, id, None),
            None => {
                let (origin, id, at) = <(String, u64, i64)>::from_prefs_value(value)?;
                (origin, id, Some(at))
            }
        };
        Some(Kept { origin, id, failed })
    }
}

/// This device's label: the one the owner saved, else its name as the system gives it.
pub(super) fn label(st: &State) -> String {
    match st.prefs.get::<String>(LABEL) {
        Some(l) if !l.trim().is_empty() => system::label_of(&l),
        _ => system::label(),
    }
}

/// Keeps `text` as this device's label (one line, cut to 40 characters; empty goes back to the
/// system's name) and, when the console keeps the device, sends it again so it is relabelled
/// there. Gives the label kept.
pub(super) fn set_label(st: &mut State, text: &str) -> String {
    let _ = match text.trim() {
        "" => st.prefs.remove(LABEL),
        t => st.prefs.set(LABEL, &system::label_of(t)),
    };
    send(st);
    label(st)
}

/// Reads the permission. Called once the saved session is back, so what it sends is signed in.
pub(super) fn start(st: &mut State) {
    st.notify.waits = system::push_waits();
    let handle = st.handle.clone();
    system::permission(move |a| land(handle, a));
}

/// The app came back to the front: the owner may have changed the permission in system settings.
/// Nothing is read before the saved session is (`start` has not run).
pub(super) fn refresh(st: &mut State) {
    if st.notify.allowed.is_some() && !st.notify.asking {
        start(st);
    }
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
        Allowed::Off => forget(st),
        Allowed::Yes => {
            take_back_old(st);
            register(st, tx);
        }
        Allowed::NotAsked | Allowed::Unavailable => take_back_old(st),
    }
    sync(st);
}

/// Asks the system for the push address through Rune's hook, which comes to [`token`], and sends
/// the one it already has. Rune's hooks do nothing on the Mac yet.
fn register(st: &mut State, tx: &mut Tx) {
    tx.register_remote_notifications();
    send(st);
}

/// The push address, or why the system gave none: kept, and sent to the console under this
/// device's label once the permission is allowed and the console is known.
pub(super) fn token(st: &mut State, got: Result<Vec<u8>, String>) {
    match got {
        Ok(t) if !t.is_empty() => st.notify.token = Some(system::hex(&t)),
        Ok(_) => return,
        Err(why) => {
            st.notify.line = Some(format!("Not sent: {why}"));
            sync(st);
            return;
        }
    }
    send(st);
}

fn send(st: &mut State) {
    if st.notify.allowed != Some(Allowed::Yes) {
        return;
    }
    let (Some(token), Some(origin)) = (st.notify.token.clone(), st.kept()) else {
        return;
    };
    let label = label(st);
    let to = origin.clone();
    let token_sent = token.clone();
    super::run(
        st,
        move |fetch| push::subscribe(fetch, &to, &token, &label, system::key().as_deref()),
        move |st, got, _| sent(st, origin, &token_sent, got),
    );
}

/// The answer to a subscription. It counts only while it is still the request this device would
/// make now: the permission is on, and the console and the address are the ones sent. An answer
/// that is not (the owner turned notifications off, changed the address or switched console while
/// it was in flight) leaves the screen and the other devices alone and takes back only the device
/// it made, which stays remembered until the console says it is gone.
fn sent(st: &mut State, origin: String, token: &str, got: Result<Option<u64>, WriteError>) {
    let current = st.notify.allowed == Some(Allowed::Yes)
        && st.kept().as_deref() == Some(origin.as_str())
        && st.notify.token.as_deref() == Some(token);
    if !current {
        if let Ok(Some(id)) = got {
            let late = Kept {
                origin,
                id,
                failed: None,
            };
            let mut all = kept(st);
            if !all.iter().any(|k| k.is(&late)) {
                all.push(late.clone());
            }
            match st.prefs.set(KEPT, &all) {
                Ok(_) => take_back(st, vec![late]),
                Err(_) => take_back_unkept(st, late),
            }
        }
        return;
    }
    let line = match got {
        Ok(Some(id)) => {
            let new = Kept {
                origin,
                id,
                failed: None,
            };
            // Every earlier device of this one is taken back: another console, or another address
            // on this one, would go on sending to it.
            let stale: Vec<Kept> = kept(st).into_iter().filter(|k| !k.is(&new)).collect();
            let mut all = stale.clone();
            all.push(new.clone());
            match st.prefs.set(KEPT, &all) {
                Ok(_) => {
                    take_back(st, stale);
                    ON.into()
                }
                Err(e) => {
                    // An id that is not kept can never be taken back at a later launch: take the
                    // device back now, and do not say it is on.
                    let _ = save(st, &stale);
                    take_back_unkept(st, new);
                    format!(
                        "Notifications could not be turned on: this device could not be remembered ({e})"
                    )
                }
            }
        }
        Ok(None) => ON.into(),
        Err(e) => e.line(),
    };
    st.notify.line = Some(line);
    sync(st);
    // The list the sheet shows has this device now.
    super::settings::load(st);
}

/// The devices the console keeps for this one.
fn kept(st: &State) -> Vec<Kept> {
    st.prefs.get(KEPT).unwrap_or_default()
}

fn save(st: &mut State, all: &[Kept]) -> Result<(), rune::prefs::PrefsError> {
    if all.is_empty() {
        st.prefs.remove(KEPT)
    } else {
        st.prefs.set(KEPT, &all.to_vec())
    }
}

/// Asks each console to take its device back. A device stays kept until the console says it is
/// gone (or never had it): while it can not be reached, wants a sign-in or refuses, the next
/// launch, or the next return to the app, tries again. One of a console no longer in use is given
/// up on in the end ([`failed`]).
fn take_back(st: &mut State, devices: Vec<Kept>) {
    for device in devices {
        let gone = device.clone();
        super::run(
            st,
            move |fetch| push::remove(fetch, &device.origin, device.id),
            move |st, got, _| {
                #[cfg(test)]
                {
                    st.notify.removals += 1;
                }
                if got.is_ok() {
                    let rest: Vec<Kept> = kept(st).into_iter().filter(|k| !k.is(&gone)).collect();
                    let _ = save(st, &rest);
                    super::settings::load(st);
                } else {
                    failed(st, &gone);
                }
            },
        );
    }
}

/// A removal that failed. A device of a console other than the one in use is kept for
/// [`GIVE_UP_MS`] from the first such failure, then forgotten.
fn failed(st: &mut State, device: &Kept) {
    if st.kept().as_deref() == Some(device.origin.as_str()) {
        return;
    }
    let mut all = kept(st);
    let Some(at) = all.iter().position(|k| k.is(device)) else {
        return;
    };
    let now = now_ms();
    match all[at].failed {
        None => all[at].failed = Some(now),
        Some(first) if now - first >= GIVE_UP_MS => {
            all.remove(at);
        }
        Some(_) => return,
    }
    let _ = save(st, &all);
}

/// A device that could not be written down: one try, since nothing remembers it.
fn take_back_unkept(st: &mut State, device: Kept) {
    super::run(
        st,
        move |fetch| {
            let _ = push::remove(fetch, &device.origin, device.id);
        },
        |_, (), _| {},
    );
}

/// Asks every console no longer in use to take its device back. It waits for no address and no
/// subscription, so at each launch it is tried, and in the end given up on ([`failed`]), whatever
/// the system gives and the console in use answers.
fn take_back_old(st: &mut State) {
    let Some(here) = st.kept() else { return };
    let old = kept(st).into_iter().filter(|k| k.origin != here).collect();
    take_back(st, old);
}

/// Off in system settings: every device the console keeps for this one is taken back.
fn forget(st: &mut State) {
    let all = kept(st);
    take_back(st, all);
}

/// A press on a notification: the confirm card of the record it names, in Needs you; else its
/// thread, at the question inside it that it names, or Home when it names no thread. An id means something only to the console that sent it,
/// and a press that may be another console's opens Home rather than that id on the wrong one. A
/// notification names the device registration it was sent to: it is this console's when that id
/// is one kept for it and none kept for another console (each console counts its own ids,
/// D-1504-1). One sent before `yardd` named it is this console's only while no device of another
/// console is kept.
pub(super) fn pressed(st: &mut State, press: impl Into<Press>) {
    let Press {
        thread,
        question,
        confirm,
        device,
    } = press.into();
    system::to_front();
    super::answers::forget(st);
    let here = st.kept();
    let all = kept(st);
    let ours = |k: &Kept| Some(&k.origin) == here.as_ref();
    let from_here = match device {
        Some(device) => {
            all.iter().any(|k| k.id == device && ours(k))
                && !all.iter().any(|k| k.id == device && !ours(k))
        }
        None => all.iter().all(ours),
    };
    if let Some(decision) = confirm.filter(|_| from_here && here.is_some()) {
        super::answers::show(st, decision);
        super::recent::open_needs(st);
        // The record is newer than the last read may be: its card comes with this one.
        super::home::refresh(st);
        return;
    }
    match (thread, here) {
        (Some(id), Some(origin)) if from_here => match question {
            Some(post) => super::thread::open_at(st, origin, id, String::new(), post),
            None => super::thread::open(st, origin, id, String::new()),
        },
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
    use rune::prefs::Prefs;

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::platform::notify::{answer, set_permission, settings_opened};
    use crate::ui::settings::tests::{reach, settings};
    use crate::ui_tests::{
        KEPT as ORIGIN, PHONE, click, compare, device_for, has, launched, read, runtime, texts,
        until, until_within,
    };

    /// A subscription answer that arrives while the permission is on and the address is the one
    /// sent.
    fn answered(st: &mut State, origin: &str, got: Result<Option<u64>, WriteError>) {
        st.notify.allowed = Some(Allowed::Yes);
        st.notify.token = Some("0a".into());
        sent(st, origin.into(), "0a", got);
    }

    fn push_on(fake: &Fake) {
        fake.serve(
            "/api/push",
            r#"{"app_off":null,"app_key_refused":false,"devices":[]}"#,
        );
    }

    /// The devices the console keeps for this one, as the app remembers them.
    fn remembered(rt: &mut Runtime<State>) -> Vec<(String, u64)> {
        read(rt, |st| {
            kept(st).into_iter().map(|k| (k.origin, k.id)).collect()
        })
    }

    fn remember(st: &mut State, origin: &str, id: u64) {
        let mut all = kept(st);
        all.push(Kept {
            origin: origin.into(),
            id,
            failed: None,
        });
        st.prefs.set(KEPT, &all).unwrap();
    }

    /// A press on a notification that names no device.
    fn unnamed(thread: Option<u64>) -> Press {
        Press {
            thread,
            question: None,
            confirm: None,
            device: None,
        }
    }

    /// A press on a notification about thread 10 that names `device`.
    fn named(device: u64) -> Press {
        Press {
            thread: Some(10),
            question: None,
            confirm: None,
            device: Some(device),
        }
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
        assert_eq!(remembered(&mut rt), vec![(ORIGIN.to_owned(), 7)]);
    }

    /// Each subscription the console was sent while this device had its notification key sends
    /// the same key, the public half of the one pair made the first time.
    #[test]
    fn every_subscription_sends_the_one_key_made_the_first_time() {
        // Three reads in a row on a host busy with the whole suite outlast `until`'s 10 seconds.
        const LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
        set_permission(Allowed::NotAsked);
        answer(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(200, r#"{"ok":true,"id":7,"text":"on"}"#);
        let mut rt = sheet(&fake);
        click(&mut rt, "notifications-turn-on");
        until_within(&mut rt, LIMIT, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0x0a])));
        until_within(&mut rt, LIMIT, |_| subscriptions(&fake).len() == 1);
        // The address changes: the subscription is sent again. The first answer may land after
        // it and take the first device back, a write of its own, so count subscriptions only.
        rt.update(|st, _| token(st, Ok(vec![0x0b])));
        until_within(&mut rt, LIMIT, |_| subscriptions(&fake).len() == 2);
        let keys: Vec<serde_json::Value> = subscriptions(&fake)
            .iter()
            .map(|body| serde_json::from_slice::<serde_json::Value>(body).unwrap()["key"].clone())
            .collect();
        let raw = base64_decode(
            keys[0]
                .as_str()
                .expect("the first subscription sends a key"),
        );
        assert_eq!((raw.len(), raw[0]), (65, 4), "a raw P-256 point: {keys:?}");
        assert_eq!(keys[0], keys[1], "the same key both times");
    }

    /// The bodies of the subscriptions written so far.
    fn subscriptions(fake: &Fake) -> Vec<Vec<u8>> {
        fake.written()
            .into_iter()
            .filter(|w| w.1.ends_with("/api/push/subscriptions") && matches!(w.0, Method::Json))
            .map(|w| w.2)
            .collect()
    }

    fn base64_decode(s: &str) -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.decode(s).unwrap()
    }

    #[test]
    fn turning_on_lists_this_device_and_lets_the_owner_send_a_test() {
        set_permission(Allowed::NotAsked);
        answer(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(
            200,
            r#"{"ok":true,"id":7,"text":"Notifications are on for this device"}"#,
        );
        let after = r#"{"app_off":null,"app_key_refused":false,"devices":[{"id":7,"kind":"apns","label":"The owner's iPhone","added_at":1796200000000,"last_sent_at":null,"failing":false}]}"#;
        fake.after_write("POST /api/push/subscriptions", "/api/push", after);
        let mut rt = sheet(&fake);
        assert!(!has(&rt, "notifications-device-7"));
        click(&mut rt, "notifications-turn-on");
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0x0a, 0xff])));
        until(&mut rt, |st| st.notify.line.is_some());
        crate::ui::settings::tests::settled(&mut rt);
        assert!(has(&rt, "notifications-device-7"), "{:?}", texts(&rt));
        click(&mut rt, "notifications-test");
        crate::ui::settings::tests::settled(&mut rt);
        let written = fake.written();
        assert_eq!(
            written.last().unwrap().1,
            format!("{ORIGIN}/api/push/test"),
            "{written:?}"
        );
        // Settings holds it too, so the sheet opened again shows it.
        let listed = read(&mut rt, |st| {
            st.screens.iter().find_map(|(_, s)| match s {
                Screen::Settings(p) => p.push.as_ref().map(|p| p.devices.len()),
                _ => None,
            })
        });
        assert_eq!(listed, Some(1));
    }

    #[test]
    fn the_owners_name_for_this_device_is_sent_and_sent_again_when_it_changes() {
        set_permission(Allowed::NotAsked);
        answer(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(
            200,
            r#"{"ok":true,"id":7,"text":"Notifications are on for this device"}"#,
        );
        let mut rt = sheet(&fake);
        crate::ui::settings::tests::fill(&mut rt, "notifications-label", "Kitchen iPad");
        click(&mut rt, "notifications-label-save");
        assert!(
            fake.written().is_empty(),
            "nothing is sent before notifications are on"
        );
        click(&mut rt, "notifications-turn-on");
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0x0a, 0xff])));
        until(&mut rt, |st| st.notify.line.is_some());
        crate::ui::settings::tests::fill(&mut rt, "notifications-label", "Desk");
        click(&mut rt, "notifications-label-save");
        assert!(fake.wait_for_writes(2, std::time::Duration::from_secs(10)));
        crate::ui::settings::tests::settled(&mut rt);
        let labels: Vec<String> = fake
            .written()
            .iter()
            .map(|w| {
                serde_json::from_slice::<serde_json::Value>(&w.2).unwrap()["label"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(labels, ["Kitchen iPad", "Desk"]);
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
            remember(st, ORIGIN, 7);
            start(st);
        });
        until(&mut rt, |st| kept(st).is_empty());
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].0, Method::Delete);
        assert_eq!(written[0].1, format!("{ORIGIN}/api/push/subscriptions/7"));
    }

    #[test]
    fn an_address_that_comes_before_the_console_is_known_is_sent_once_the_session_is_back() {
        set_permission(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        fake.require_session("session-token");
        fake.answer_writes(200, r#"{"ok":true,"id":9,"text":"on"}"#);
        let mut rt = runtime(&fake, Prefs::memory(), PHONE);
        // The launch with no address kept reads the permission at once.
        rt.update(|st, _| super::super::signin::restore(st));
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0xab])));
        rt.frame(1.0 / 60.0);
        assert!(fake.written().is_empty(), "no console yet");
        // The owner enters the address; the Keychain holds that console's session.
        rt.update(|st, _| {
            st.prefs.set(super::super::ORIGIN, ORIGIN).unwrap();
            let held = super::super::signin::service(ORIGIN);
            st.keychain.write(&held, ORIGIN, b"session-token").unwrap();
            super::super::signin::restore(st);
        });
        until(&mut rt, |st| st.notify.line.is_some());
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].1, format!("{ORIGIN}/api/push/subscriptions"));
        let line = read(&mut rt, |st| st.notify.line.clone());
        assert_eq!(line.as_deref(), Some(ON), "sent with the restored session");
    }

    #[test]
    fn a_device_whose_id_can_not_be_kept_is_taken_back_and_not_called_on() {
        set_permission(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        fake.require_session("session-token");
        fake.answer_writes(200, r#"{"ok":true,"id":9,"text":"on"}"#);
        // A prefs file whose folder can not be made: every save fails, the values stay for the run.
        let dir = std::env::temp_dir().join(format!("yard-t302-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("file"), b"").unwrap();
        let prefs = Prefs::at(dir.join("file").join("prefs.json"));
        let mut rt = runtime(&fake, prefs, PHONE);
        rt.update(|st, _| {
            assert!(
                st.prefs.set(super::super::ORIGIN, ORIGIN).is_err(),
                "saves fail"
            );
            let held = super::super::signin::service(ORIGIN);
            st.keychain.write(&held, ORIGIN, b"session-token").unwrap();
            super::super::signin::restore(st);
        });
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0xab])));
        until(&mut rt, |_| fake.written().len() == 2);
        let written = fake.written();
        assert_eq!(written[0].0, Method::Json, "{written:?}");
        assert_eq!(written[0].1, format!("{ORIGIN}/api/push/subscriptions"));
        assert_eq!(written[1].0, Method::Delete, "{written:?}");
        assert_eq!(written[1].1, format!("{ORIGIN}/api/push/subscriptions/9"));
        let (line, kept) = read(&mut rt, |st| (st.notify.line.clone(), self::kept(st)));
        let line = line.unwrap();
        assert!(
            line.starts_with("Notifications could not be turned on"),
            "{line}"
        );
        assert!(kept.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_console_that_refuses_the_removal_keeps_the_device_and_one_that_lost_it_clears_it() {
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        let keep = |rt: &mut Runtime<State>| {
            set_permission(Allowed::Off);
            rt.update(|st, _| {
                if kept(st).is_empty() {
                    remember(st, ORIGIN, 7);
                }
                start(st);
            });
        };
        fake.answer_writes(500, r#"{"error":"store"}"#);
        keep(&mut rt);
        until(&mut rt, |st| st.notify.removals == 1);
        assert_eq!(
            remembered(&mut rt),
            vec![(ORIGIN.to_owned(), 7)],
            "a refused removal is tried again next launch"
        );
        fake.answer_writes(404, r#"{"error":"not_found"}"#);
        keep(&mut rt);
        until(&mut rt, |st| st.notify.removals == 2);
        assert!(remembered(&mut rt).is_empty(), "the console has none");
    }

    #[test]
    fn a_new_address_or_console_takes_the_earlier_device_back_and_keeps_it_until_gone() {
        set_permission(Allowed::Yes);
        let other = "https://other.example";
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        rt.update(|st, _| remember(st, other, 7));
        // The earlier console can not be reached: its device stays kept beside the new one.
        fake.answer_writes(500, r#"{"error":"store"}"#);
        rt.update(|st, _| answered(st, ORIGIN, Ok(Some(9))));
        until(&mut rt, |st| st.notify.removals == 1);
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].0, Method::Delete);
        assert_eq!(written[0].1, format!("{other}/api/push/subscriptions/7"));
        assert_eq!(
            remembered(&mut rt),
            vec![(other.to_owned(), 7), (ORIGIN.to_owned(), 9)]
        );
        // Turned off later: both are taken back, the one this console lost too.
        fake.answer_writes(404, r#"{"error":"not_found"}"#);
        set_permission(Allowed::Off);
        rt.update(|st, _| start(st));
        until(&mut rt, |st| st.notify.removals == 3);
        assert!(remembered(&mut rt).is_empty());
        let urls: Vec<String> = fake.written().into_iter().map(|w| w.1).collect();
        assert!(
            urls.contains(&format!("{ORIGIN}/api/push/subscriptions/9")),
            "{urls:?}"
        );
    }

    #[test]
    fn a_rotated_address_on_the_same_console_takes_the_old_id_back() {
        set_permission(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(200, r#"{"ok":true}"#);
        let mut rt = settings(&fake);
        rt.update(|st, _| remember(st, ORIGIN, 7));
        rt.update(|st, _| answered(st, ORIGIN, Ok(Some(8))));
        until(&mut rt, |st| st.notify.removals == 1);
        let written = fake.written();
        assert_eq!(written[0].1, format!("{ORIGIN}/api/push/subscriptions/7"));
        assert_eq!(remembered(&mut rt), vec![(ORIGIN.to_owned(), 8)]);
        // The same id again is not taken back.
        rt.update(|st, _| answered(st, ORIGIN, Ok(Some(8))));
        rt.frame(1.0 / 60.0);
        assert_eq!(fake.written().len(), 1);
        assert_eq!(remembered(&mut rt), vec![(ORIGIN.to_owned(), 8)]);
    }

    #[test]
    fn coming_back_from_system_settings_reads_the_permission_again() {
        set_permission(Allowed::Off);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(200, r#"{"ok":true,"id":7,"text":"on"}"#);
        let mut rt = sheet(&fake);
        rt.update(|st, _| start(st));
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Off));
        // The owner turns them on in system settings and returns to the app.
        set_permission(Allowed::Yes);
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0x0a])));
        until(&mut rt, |st| st.notify.line.is_some());
        assert_eq!(remembered(&mut rt), vec![(ORIGIN.to_owned(), 7)]);
        // And turns them off again.
        set_permission(Allowed::Off);
        rt.update(|st, _| refresh(st));
        until(&mut rt, |st| st.notify.removals == 1);
        assert!(remembered(&mut rt).is_empty());
    }

    #[test]
    fn a_return_before_the_session_is_back_reads_nothing() {
        set_permission(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        let mut rt = runtime(&fake, Prefs::memory(), PHONE);
        rt.update(|st, _| refresh(st));
        rt.frame(1.0 / 60.0);
        assert_eq!(read(&mut rt, |st| st.notify.allowed), None);
    }

    #[test]
    fn the_mac_says_push_waits_on_rune_and_offers_no_press() {
        set_permission(Allowed::NotAsked);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = sheet(&fake);
        rt.update(|st, _| {
            st.notify.waits = true;
            sync(st);
        });
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        assert!(shown.contains(&system::WAITS.to_owned()), "{shown:?}");
        assert!(
            !shown.contains(&"Turn on notifications".to_owned()),
            "{shown:?}"
        );
    }

    #[test]
    fn a_mac_on_a_pin_with_the_hook_turns_notifications_on_like_the_iphone() {
        set_permission(Allowed::NotAsked);
        answer(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(200, r#"{"ok":true,"id":5,"text":"on"}"#);
        let mut rt = sheet(&fake);
        rt.update(|st, _| {
            st.notify.waits = system::waits(true, true);
            sync(st);
        });
        rt.frame(1.0 / 60.0);
        let shown = texts(&rt);
        assert!(
            shown.contains(&"Turn on notifications".to_owned()),
            "{shown:?}"
        );
        assert!(!shown.contains(&system::WAITS.to_owned()), "{shown:?}");
        click(&mut rt, "notifications-turn-on");
        until(&mut rt, |st| st.notify.allowed == Some(Allowed::Yes));
        rt.update(|st, _| token(st, Ok(vec![0x0b])));
        until(&mut rt, |st| st.notify.line.is_some());
        assert_eq!(remembered(&mut rt), vec![(ORIGIN.to_owned(), 5)]);
    }

    /// The urls of the deletes the console was sent.
    fn deletes(fake: &Fake) -> Vec<String> {
        fake.written()
            .into_iter()
            .filter(|w| w.0 == Method::Delete)
            .map(|w| w.1)
            .collect()
    }

    #[test]
    fn a_subscription_answered_after_notifications_went_off_is_taken_back() {
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        rt.update(|st, _| {
            st.notify.allowed = Some(Allowed::Yes);
            st.notify.token = Some("0a".into());
        });
        // The owner turns them off while the request is out: `forget` finds nothing yet.
        rt.update(|st, _| allowed(st, Allowed::Off, &mut Tx::default()));
        rt.update(|st, _| sent(st, ORIGIN.into(), "0a", Ok(Some(7))));
        until(&mut rt, |st| st.notify.removals == 1);
        assert_eq!(
            deletes(&fake),
            vec![format!("{ORIGIN}/api/push/subscriptions/7")]
        );
        assert!(remembered(&mut rt).is_empty());
        let line = read(&mut rt, |st| st.notify.line.clone());
        assert_ne!(line.as_deref(), Some(ON), "it is not on");
    }

    #[test]
    fn a_late_answer_from_another_console_takes_back_only_its_own_device() {
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        rt.update(|st, _| {
            st.notify.allowed = Some(Allowed::Yes);
            st.notify.token = Some("0a".into());
            // This console's subscription is made and kept; then console A's answer arrives.
            remember(st, ORIGIN, 9);
            sent(st, "https://other.example".into(), "0a", Ok(Some(4)));
        });
        until(&mut rt, |st| st.notify.removals == 1);
        let gone = deletes(&fake);
        assert_eq!(
            gone,
            vec!["https://other.example/api/push/subscriptions/4".to_owned()],
            "this console's device is not touched: {gone:?}"
        );
        assert!(remembered(&mut rt).contains(&(ORIGIN.to_owned(), 9)));
    }

    #[test]
    fn a_press_while_another_console_still_holds_a_device_opens_home_not_its_thread() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        rt.update(|st, _| {
            remember(st, "https://other.example", 7);
            remember(st, ORIGIN, 9);
            pressed(st, unnamed(Some(10)));
        });
        until(&mut rt, |st| matches!(st.top(), Screen::Home(_)));
        // Once the other console has answered, the press opens its thread.
        rt.update(|st, _| {
            st.prefs
                .set(
                    KEPT,
                    &vec![Kept {
                        origin: ORIGIN.into(),
                        id: 9,
                        failed: None,
                    }],
                )
                .unwrap();
            pressed(st, unnamed(Some(10)));
        });
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 10),
        );
    }

    /// The system's click, with what `yardd` puts in it, for a notification this console sent to
    /// this device, while a console that is gone has not answered the removal of its device.
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn a_press_for_this_console_opens_its_thread_while_a_gone_console_keeps_a_device() {
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        fake.answer_writes(500, r#"{"error":"store"}"#);
        rt.update(|st, _| {
            remember(st, "https://gone.example", 7);
            answered(st, ORIGIN, Ok(Some(9)));
        });
        until(&mut rt, |st| st.notify.removals == 1);
        let click = rune_notify::Click {
            id: "thread-10".into(),
            info: [("thread", "10"), ("device", "9")]
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        };
        rt.update(|st, _| pressed(st, system::press_of(&click)));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 10),
        );
    }

    #[test]
    fn a_press_opens_its_thread_or_home() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        rt.update(|st, _| pressed(st, unnamed(Some(10))));
        until(
            &mut rt,
            |st| matches!(st.top(), Screen::Thread(t) if t.id == 10),
        );
        rt.update(|st, _| pressed(st, unnamed(None)));
        until(&mut rt, |st| matches!(st.top(), Screen::Home(_)));
    }

    /// The notification of a question inside a thread opens the thread at that question.
    #[test]
    fn a_press_naming_a_question_opens_its_thread_at_the_question() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        rt.update(|st, _| {
            let press = Press {
                thread: Some(10),
                question: Some(12),
                ..Press::default()
            };
            pressed(st, press)
        });
        rt.frame(1.0 / 60.0);
        let at = |st: &State| match st.top() {
            Screen::Thread(t) => Some((t.id, t.asked)),
            _ => None,
        };
        assert_eq!(read(&mut rt, at), Some((10, Some(12))));
    }

    fn on_thread_10(st: &State) -> bool {
        matches!(st.top(), Screen::Thread(t) if t.id == 10)
    }

    /// The system's click reaches the handler the app set, while a console that is gone still has
    /// a device remembered: a click that launched the app, one while it runs, and one while it is
    /// hidden behind another, which then comes back and tries the removal again.
    #[test]
    fn a_click_opens_its_thread_however_the_app_stood_while_a_gone_console_keeps_a_device() {
        let _alone = crate::ended::FOCUS_TESTS
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        set_permission(Allowed::Yes);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        fake.answer_writes(500, r#"{"error":"store"}"#);
        let mut prefs = Prefs::memory();
        prefs.set(super::super::ORIGIN, ORIGIN).unwrap();
        let held = |origin: &str, id| Kept {
            origin: origin.into(),
            id,
            failed: None,
        };
        let both = vec![held("https://gone.example", 7), held(ORIGIN, 9)];
        prefs.set(KEPT, &both).unwrap();
        let app = super::super::app(Arc::clone(&fake) as _, prefs, device_for(PHONE));
        let tap = || system::click(&[("thread", "10"), ("device", "9")]);

        // Closed: the click that launched the app is there before it runs.
        tap();
        let mut rt = launched(app, PHONE);
        until(&mut rt, on_thread_10);
        until(&mut rt, |st| st.notify.removals == 1);
        assert!(
            read(&mut rt, on_thread_10),
            "it stays once the app is ready"
        );

        // Running.
        rt.update(|st, _| super::super::home::go_home(st));
        tap();
        until(&mut rt, on_thread_10);

        // In the background.
        rt.update(|st, _| super::super::home::go_home(st));
        rt.window_focus(false);
        rt.set_live_visible(false);
        assert!(read(&mut rt, |st| st.behind && st.hidden));
        let tried = read(&mut rt, |st| st.notify.removals);
        tap();
        rt.set_live_visible(true);
        rt.window_focus(true);
        until(&mut rt, on_thread_10);
        until(&mut rt, |st| st.notify.removals > tried);
        assert!(read(&mut rt, |st| !st.behind && !st.hidden));
        assert!(read(&mut rt, on_thread_10));
    }

    /// The system gives no address, and later the console in use refuses the subscription: each
    /// launch still asks the console no longer in use, and gives it up after the days.
    #[test]
    fn a_launch_drops_an_old_consoles_device_though_nothing_is_subscribed() {
        set_permission(Allowed::Yes);
        let old = "https://gone.example";
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        fake.answer_writes(500, r#"{"error":"store"}"#);
        rt.update(|st, _| {
            remember(st, old, 7);
            remember(st, ORIGIN, 9);
            super::super::signin::restore(st);
        });
        until(&mut rt, |st| st.notify.removals == 1);
        rt.update(|st, _| {
            let mut all = kept(st);
            assert!(all[0].failed.is_some(), "the days have started");
            all[0].failed = Some(now_ms() - GIVE_UP_MS);
            save(st, &all).unwrap();
            // The next launch has an address, which the console in use does not take.
            token(st, Ok(vec![0x0a]));
        });
        until(&mut rt, |st| st.notify.line.is_some());
        rt.update(|st, _| super::super::signin::restore(st));
        until(&mut rt, |st| st.notify.removals == 2);
        assert_eq!(remembered(&mut rt), vec![(ORIGIN.to_owned(), 9)]);
        let gone = format!("{old}/api/push/subscriptions/7");
        assert_eq!(deletes(&fake), vec![gone.clone(), gone]);
    }

    #[test]
    fn a_press_naming_another_device_opens_home_and_one_naming_none_waits_for_one_console() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        rt.update(|st, _| {
            remember(st, "https://gone.example", 7);
            remember(st, ORIGIN, 9);
        });
        let opens = |rt: &mut Runtime<State>, press: Press| {
            rt.update(move |st, _| {
                super::super::home::go_home(st);
                pressed(st, press);
            });
            rt.frame(1.0 / 60.0);
            read(rt, on_thread_10)
        };
        assert!(opens(&mut rt, named(9)), "this console's device");
        assert!(!opens(&mut rt, named(7)), "the other console's device");
        assert!(!opens(&mut rt, named(3)), "a device kept for neither");
        assert!(
            !opens(&mut rt, unnamed(Some(10))),
            "none named: two consoles"
        );
        rt.update(|st, _| save(st, &kept(st)[1..]).unwrap());
        assert!(opens(&mut rt, unnamed(Some(10))), "none named: one console");
        assert!(!opens(&mut rt, named(7)), "another id on one console");
    }

    /// Each console counts its own ids, so two can give this device the same one (D-1504-1).
    #[test]
    fn a_press_naming_an_id_that_two_consoles_gave_this_device_opens_home() {
        let fake = Arc::new(Fake::console());
        let mut rt = settings(&fake);
        rt.update(|st, _| {
            remember(st, "https://gone.example", 9);
            remember(st, ORIGIN, 9);
            super::super::home::go_home(st);
            pressed(st, named(9));
        });
        rt.frame(1.0 / 60.0);
        assert!(read(&mut rt, |st| matches!(st.top(), Screen::Home(_))));
    }

    #[test]
    fn an_old_consoles_device_is_dropped_seven_days_after_its_first_failed_removal() {
        set_permission(Allowed::Yes);
        let old = "https://gone.example";
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        fake.answer_writes(500, r#"{"error":"store"}"#);
        // As a launch leaves it: this console's address sent, the old one's device asked for again.
        let launch = |rt: &mut Runtime<State>, tries: u32| {
            rt.update(|st, _| answered(st, ORIGIN, Ok(Some(9))));
            until(rt, |st| st.notify.removals == tries);
        };
        let first_failed = |rt: &mut Runtime<State>| {
            read(rt, |st| {
                kept(st)
                    .into_iter()
                    .find(|k| k.origin == old)
                    .map(|k| k.failed)
            })
        };
        let failed_at = |rt: &mut Runtime<State>, at: i64| {
            rt.update(move |st, _| {
                let mut all = kept(st);
                all.iter_mut()
                    .filter(|k| k.origin == old)
                    .for_each(|k| k.failed = Some(at));
                save(st, &all).unwrap();
            });
        };

        // An entry saved before this change: the days start at its first failed try.
        rt.update(|st, _| st.prefs.set(KEPT, &vec![(old, 7_u64)]).unwrap());
        let before = now_ms();
        launch(&mut rt, 1);
        let stamp = first_failed(&mut rt).expect("still kept").expect("stamped");
        assert!((before..=now_ms()).contains(&stamp), "{stamp}");
        // A later failure does not start them again.
        let nearly = now_ms() - GIVE_UP_MS + 60_000;
        failed_at(&mut rt, nearly);
        launch(&mut rt, 2);
        assert_eq!(first_failed(&mut rt), Some(Some(nearly)), "not before");
        failed_at(&mut rt, now_ms() - GIVE_UP_MS);
        launch(&mut rt, 3);
        assert_eq!(first_failed(&mut rt), None, "dropped after 7 days");
        assert_eq!(remembered(&mut rt), vec![(ORIGIN.to_owned(), 9)]);
    }

    #[test]
    fn the_console_in_use_is_never_given_up_on() {
        set_permission(Allowed::Off);
        let fake = Arc::new(Fake::console());
        push_on(&fake);
        let mut rt = settings(&fake);
        fake.answer_writes(500, r#"{"error":"store"}"#);
        rt.update(|st, _| {
            remember(st, ORIGIN, 7);
            start(st);
        });
        until(&mut rt, |st| st.notify.removals == 1);
        assert_eq!(
            read(&mut rt, |st| kept(st)[0].failed),
            None,
            "no days counted against it"
        );
    }
}
