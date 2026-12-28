//! Notifications, opened from Settings (app.md, Notifications; console-api.md, Notifications).
//! First this device's notifications, from `notify::Status`: "Turn on notifications", which shows
//! the system's prompt once; "Notifications are off in system settings" with "Open settings" once
//! refused or turned off there; the line the console answered once the address is sent, and then a
//! word to remove the Home Screen page's entry for this device. On a Mac whose Rune pin lacks the
//! push hook (`MAC_HOOKS`), it says "Push to this Mac waits on a Rune update" in their place. While
//! push to the app is off, the line `yardd` sends in `app_off` stands in for all of that and for
//! the app's devices. Beside the device's own line, its label, which names it in the list and which
//! "Save name" sends again. Then, from `GET /api/push`: the three switches, saved whole on each
//! toggle; the devices, each with "Remove"; and "Send a test". Edit for the sheet's rows and its
//! writes. A switch shows its new value while its save is out (`pending`) and `push` takes it only
//! when the save is answered ok, so a refusal, a cancelled sign-in or a write that never started
//! leaves the switch where the console has it, whether or not a read follows.

use rune::{El, ScrollSpec, TextEdit, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Switch, TextInput};

use super::notify::{self, Status};
use super::settings::{self, head, heading, note};
use super::{Device, Screen, State};
use crate::client::picture::WriteError;
use crate::client::push::{self, Push, Switches};
use crate::platform::notify::Allowed;

pub(crate) struct Notifications {
    /// `GET /api/push`, as Settings last read it; `None` when that read failed.
    pub(crate) push: Option<Push>,
    /// The switches as the owner last set them, while that save is out.
    pub(crate) pending: Option<Switches>,
    /// This device's label, as it is edited.
    pub(crate) label: TextEdit,
    /// This device's notifications.
    pub(crate) status: Status,
    /// A write is out.
    pub(crate) busy: bool,
    /// The line the last write left.
    pub(crate) said: Option<String>,
}

impl Notifications {
    pub(crate) fn new(push: Option<Push>, status: Status, label: String) -> Notifications {
        Notifications {
            push,
            pending: None,
            label: TextEdit::new(label),
            status,
            busy: false,
            said: None,
        }
    }
}

/// The three switches, in the console's order and words.
const SWITCHES: [(&str, &str); 3] = [
    (
        "needs_you",
        "A thread needs you: a question, a post that tags you, a record to confirm",
    ),
    ("alerts", "An alert"),
    ("replies", "Every reply in my threads"),
];

fn switch<'a>(s: &'a mut Switches, name: &str) -> &'a mut bool {
    match name {
        "needs_you" => &mut s.needs_you,
        "alerts" => &mut s.alerts,
        _ => &mut s.replies,
    }
}

fn find(st: &mut State) -> Option<&mut Notifications> {
    match st.top_mut() {
        Screen::Notifications(n) => Some(n),
        _ => None,
    }
}

/// Flips one switch and saves all three. The new value shows while the save is out and is kept
/// only when it is answered ok.
fn toggle(st: &mut State, name: &'static str) {
    let Some(n) = find(st).filter(|n| !n.busy) else {
        return;
    };
    let Some(p) = n.push.as_ref() else {
        return;
    };
    let mut switches = p.settings;
    let on = switch(&mut switches, name);
    *on = !*on;
    n.pending = Some(switches);
    n.busy = true;
    settings::send(st, move |f, o| push::save(f, o, &switches), saved);
}

/// A saved switch says nothing and is kept; a refused one says why and the switch stays as it was.
fn saved(screen: &mut Screen, answer: Result<String, WriteError>) {
    if let Screen::Notifications(n) = screen {
        n.busy = false;
        let pending = n.pending.take();
        n.said = match answer {
            Ok(_) => {
                if let (Some(p), Some(s)) = (n.push.as_mut(), pending) {
                    p.settings = s;
                }
                None
            }
            Err(e) => Some(e.line()),
        };
    }
}

/// "Save name": the label this device is listed under, sent again when it is on.
fn save_name(st: &mut State) {
    let Some(n) = find(st).filter(|n| !n.busy) else {
        return;
    };
    let text = n.label.text.clone();
    let label = notify::set_label(st, &text);
    if let Some(n) = find(st) {
        n.label = TextEdit::new(label);
        n.said = Some("The name is saved".into());
    }
}

fn remove(st: &mut State, id: u64) {
    let Some(n) = find(st).filter(|n| !n.busy) else {
        return;
    };
    n.busy = true;
    settings::send(
        st,
        move |f, o| push::remove(f, o, id).map(|()| "The device is removed".to_owned()),
        landed,
    );
}

fn test(st: &mut State) {
    let Some(n) = find(st).filter(|n| !n.busy) else {
        return;
    };
    n.busy = true;
    settings::send(st, push::test, landed);
}

fn landed(screen: &mut Screen, answer: Result<String, WriteError>) {
    if let Screen::Notifications(n) = screen {
        n.busy = false;
        n.said = Some(settings::said(answer, "Done"));
    }
}

pub(crate) fn view(n: &Notifications, k: &Kit, back: bool, device: &Device) -> El {
    let off = n.push.as_ref().and_then(|p| p.app_off.clone());
    let mut body = col().w_full();
    body = match &off {
        Some(off) => body.child(note(off.clone(), k).key("notifications-off")),
        None => this_device(body, n, k),
    };
    body = match &n.push {
        Some(p) => console(body, n, p, off.is_some(), k),
        None => body
            .child(note("Could not read the switches and devices", k).key("notifications-unread")),
    };
    if let Some(said) = &n.said {
        body = body.child(note(said.clone(), k).key("notifications-said"));
    }
    col()
        .key("notifications")
        .w_full()
        .h_full()
        .child(head("Notifications", back, k))
        .child(
            col()
                .key("notifications-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(super::settings::column(body, k, device)),
        )
}

/// This device's own notifications, and once they are on, the word about the page's entry.
fn this_device(out: El, n: &Notifications, k: &Kit) -> El {
    let s = &n.status;
    if s.waits {
        return out.child(note(crate::platform::notify::WAITS, k).key("notifications-line"));
    }
    let press = |words: &str, key: &str, go: fn(&mut State)| {
        row().px(16.0).pt(12.0).child(
            super::wrapping(words.to_owned(), k, |b| {
                b.variant(ButtonVariant::Contrast)
                    .disabled(s.asking)
                    .on_press(go)
            })
            .key(key.to_owned()),
        )
    };
    let named = |out: El| {
        out.child(
            col()
                .w_full()
                .px(16.0)
                .pt(12.0)
                .gap(8.0)
                .child(
                    TextInput::new(&n.label)
                        .selection_color(crate::ui::theme::selection(k))
                        .label("This device's name")
                        .width(None)
                        .read_only(n.busy)
                        .on_edit_opt(|st: &mut State| match st.top_mut() {
                            Screen::Notifications(n) => Some(&mut n.label),
                            // Rune may ask after the screen has gone (t-1177): the event is dropped.
                            _ => None,
                        })
                        .build(k)
                        .key("notifications-label"),
                )
                .child(
                    row().child(
                        Button::new("Save name")
                            .variant(ButtonVariant::Contrast)
                            .disabled(n.busy)
                            .on_press(save_name)
                            .build(k)
                            .key("notifications-label-save"),
                    ),
                ),
        )
    };
    match s.allowed {
        Some(Allowed::Off) => out
            .child(note("Notifications are off in system settings", k).key("notifications-line"))
            .child(press(
                "Open settings",
                "notifications-settings",
                notify::open_settings,
            )),
        Some(Allowed::Unavailable) => out.child(
            note("This build of the app can not show notifications", k).key("notifications-line"),
        ),
        Some(Allowed::Yes) => {
            let on = s.line.as_deref() == Some(notify::ON);
            named(out.child(
                note(s.line.clone().unwrap_or_else(|| "Turning on notifications".into()), k)
                    .key("notifications-line"),
            ))
            .children(on.then(|| {
                note(
                    "If this device also has the console's page on its Home Screen, remove that page's entry below, or each notification comes twice",
                    k,
                )
                .key("notifications-twice")
            }))
        }
        None | Some(Allowed::NotAsked) => named(out.child(press(
            "Turn on notifications",
            "notifications-turn-on",
            notify::ask,
        ))),
    }
}

/// The switches, the devices and "Send a test". While push to the app is off its devices are not
/// listed: the off line stands in for them.
fn console(mut out: El, n: &Notifications, p: &Push, app_off: bool, k: &Kit) -> El {
    out = out.child(heading("Send a notification when", k));
    for (name, words) in SWITCHES {
        let mut s = n.pending.unwrap_or(p.settings);
        let on = *switch(&mut s, name);
        // The words wrap beside the switch, which they name: the kit's own label does not wrap.
        out = out.child(
            row()
                .w_full()
                .px(16.0)
                .py(6.0)
                .gap(12.0)
                .items_center()
                .child(
                    text(words)
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    Switch::new(on)
                        .disabled(n.busy)
                        .on_toggle(move |st: &mut State| toggle(st, name))
                        .build(k)
                        .label(words)
                        .key(format!("notifications-switch-{name}")),
                ),
        );
    }
    out = out.child(heading("Devices", k));
    let shown: Vec<_> = p
        .devices
        .iter()
        .filter(|d| !(app_off && d.kind == "apns"))
        .collect();
    if shown.is_empty() {
        out = out.child(note("No device has notifications on.", k).key("notifications-none"));
    }
    for d in &shown {
        out = out.child(device(d, n.busy, k));
    }
    out.child(
        row().px(16.0).pt(12.0).pb(16.0).child(
            Button::new("Send a test")
                .variant(ButtonVariant::Contrast)
                .disabled(n.busy || shown.is_empty())
                .on_press(test)
                .build(k)
                .key("notifications-test"),
        ),
    )
}

fn device(d: &push::Device, busy: bool, k: &Kit) -> El {
    let what = if d.kind == "apns" {
        "Yard app"
    } else {
        "Home Screen page"
    };
    let sent = match d.last_sent_at {
        Some(at) => format!("Last sent to {}", super::when(at)),
        None => "Nothing sent yet".to_owned(),
    };
    let mut detail = format!("{what} · {sent}");
    if d.failing {
        detail.push_str(". Sends are failing");
    }
    let id = d.id;
    row()
        .key(format!("notifications-device-{id}"))
        .w_full()
        .px(16.0)
        .py(8.0)
        .gap(8.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(d.label.clone())
                        .font(k.ty.ui)
                        .color(k.c.text_base)
                        .wrap(),
                )
                .child(
                    text(detail)
                        .font(k.ty.small)
                        .color(if d.failing {
                            k.c.danger.fg
                        } else {
                            k.c.text_muted
                        })
                        .wrap(),
                ),
        )
        .child(
            Button::new("Remove")
                .variant(ButtonVariant::Danger)
                .disabled(busy)
                .on_press(move |st: &mut State| remove(st, id))
                .build(k)
                .label(format!("Remove {}", d.label))
                .key(format!("notifications-remove-{id}")),
        )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use rune::Runtime;
    use serde_json::{Value, json};

    use super::*;
    use crate::client::Method;
    use crate::fixtures::Fake;
    use crate::ui::settings::tests::{reach, settings, settled};
    use crate::ui_tests::{KEPT, PHONE, click, compare, has, rect, texts};

    /// `GET /api/push` with push to the app on: the fixture's two pages and one app device.
    fn push_on() -> Value {
        let mut p: Value = serde_json::from_str(crate::fixtures::push::PUSH).unwrap();
        p["app_off"] = Value::Null;
        p["devices"].as_array_mut().unwrap().push(json!({
            "id": 3, "kind": "apns", "label": "iPhone", "added_at": 1796200000000u64,
            "last_sent_at": null, "failing": false
        }));
        p
    }

    fn sheet(fake: &Arc<Fake>, push: &Value) -> Runtime<State> {
        fake.serve("/api/push", push.to_string());
        let mut rt = settings(fake);
        reach(&mut rt, "settings-notifications");
        click(&mut rt, "settings-notifications");
        assert!(has(&rt, "notifications"), "{:?}", texts(&rt));
        rt
    }

    #[test]
    fn the_sheet_holds_the_three_switches_and_every_device() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        let shown = texts(&rt);
        for words in [
            "Turn on notifications",
            "Send a notification when",
            "A thread needs you: a question, a post that tags you, a record to confirm",
            "An alert",
            "Every reply in my threads",
            "Devices",
            "iPhone, Safari",
            "Mac, Safari",
            "iPhone",
            "Home Screen page · Nothing sent yet. Sends are failing",
            "Yard app · Nothing sent yet",
            "Send a test",
        ] {
            assert!(shown.contains(&words.to_owned()), "{words} in {shown:?}");
        }
        for key in [
            "notifications-remove-1",
            "notifications-remove-2",
            "notifications-remove-3",
        ] {
            assert!(has(&rt, key), "{key}");
        }
        compare(&mut rt, "notifications-devices-phone");
    }

    #[test]
    fn a_switch_that_is_off_shows_against_the_page() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        for dark in [false, true] {
            rt.set_system_dark(dark);
            // Let what fades in finish, so the colours are the ones the screen settles on.
            for _ in 0..60 {
                if !rt.frame(1.0 / 60.0) && rt.wake_deadline().is_none() {
                    break;
                }
            }
            let [x, y, w, h] = rect(&rt, "notifications-switch-replies");
            let (pw, _, rgba) = rt
                .capture_subtree_pixels("kit-root")
                .expect("the screen renders with no window")
                .to_rgba()
                .expect("the render has pixels");
            let scale = pw as f32 / PHONE.0;
            let at = |x: f32| {
                let i = ((y + h / 2.0) * scale) as usize * pw as usize + (x * scale) as usize;
                [rgba[i * 4], rgba[i * 4 + 1], rgba[i * 4 + 2]]
            };
            // Off, the thumb is at the left: its middle, the track right of it, the page beside.
            let (thumb, track, page) = (at(x + h * 0.75), at(x + w - h * 0.4), at(x - h * 0.4));
            let apart = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) >= 0x20);
            assert!(
                apart(track, page),
                "dark={dark}: track {track:?}, page {page:?}"
            );
            assert!(
                apart(track, thumb),
                "dark={dark}: track {track:?}, thumb {thumb:?}"
            );
        }
    }

    #[test]
    fn a_toggle_saves_all_three_switches() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        let mut after = push_on();
        after["settings"]["replies"] = json!(true);
        fake.after_write("POST /api/push/settings", "/api/push", after.to_string());
        fake.answer_writes(
            200,
            r#"{"ok":true,"settings":{"needs_you":true,"alerts":true,"replies":true}}"#,
        );
        click(&mut rt, "notifications-switch-replies");
        settled(&mut rt);
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        let (method, url, body) = &written[0];
        assert_eq!(
            (method, url.as_str()),
            (&Method::Json, format!("{KEPT}/api/push/settings").as_str())
        );
        let body: Value = serde_json::from_slice(body).unwrap();
        assert_eq!(
            body,
            json!({"needs_you": true, "alerts": true, "replies": true})
        );
        assert!(
            !has(&rt, "notifications-said"),
            "a saved switch says nothing"
        );
        let on = crate::ui_tests::read(&mut rt, |st| match st.top() {
            Screen::Notifications(n) => n.push.as_ref().map(|p| p.settings.replies),
            _ => None,
        });
        assert_eq!(on, Some(true));
    }

    #[test]
    fn a_refused_save_says_why_and_the_switch_goes_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        fake.answer_writes(
            400,
            r#"{"ok":false,"error":"bad_request","text":"The switches could not be saved"}"#,
        );
        click(&mut rt, "notifications-switch-alerts");
        settled(&mut rt);
        assert!(has(&rt, "notifications-said"), "{:?}", texts(&rt));
        let on = crate::ui_tests::read(&mut rt, |st| match st.top() {
            Screen::Notifications(n) => n.push.as_ref().map(|p| p.settings.alerts),
            _ => None,
        });
        assert_eq!(on, Some(true), "the re-read puts the switch back");
    }

    fn alerts_and_pending(rt: &mut Runtime<State>) -> (Option<bool>, Option<bool>) {
        crate::ui_tests::read(rt, |st| match st.top() {
            Screen::Notifications(n) => (
                n.push.as_ref().map(|p| p.settings.alerts),
                n.pending.map(|s| s.alerts),
            ),
            _ => (None, None),
        })
    }

    #[test]
    fn a_refused_save_whose_read_also_fails_still_puts_the_switch_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        fake.answer_writes(
            400,
            r#"{"ok":false,"error":"bad_request","text":"The switches could not be saved"}"#,
        );
        fake.fail_reads("/api/push", Some(500));
        click(&mut rt, "notifications-switch-alerts");
        settled(&mut rt);
        assert!(has(&rt, "notifications-said"), "{:?}", texts(&rt));
        assert_eq!(
            alerts_and_pending(&mut rt),
            (Some(true), None),
            "the read failed and the switch is back"
        );
        // A later toggle submits what the console holds, not the refused value.
        click(&mut rt, "notifications-switch-replies");
        settled(&mut rt);
        let written = fake.written();
        let body: Value = serde_json::from_slice(&written[1].2).unwrap();
        assert_eq!(
            body,
            json!({"needs_you": true, "alerts": true, "replies": true})
        );
    }

    #[test]
    fn a_save_that_never_gets_an_answer_puts_the_switch_back() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        fake.lose_writes(false);
        fake.fail_reads("/api/push", Some(500));
        click(&mut rt, "notifications-switch-alerts");
        settled(&mut rt);
        assert!(has(&rt, "notifications-said"), "{:?}", texts(&rt));
        assert_eq!(alerts_and_pending(&mut rt), (Some(true), None));
    }

    #[test]
    fn a_read_that_lands_while_a_switch_is_saving_does_not_undo_it() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        // The read after the first save, which is the console's state with a new device in it.
        let mut first = push_on();
        first["settings"]["replies"] = json!(true);
        first["devices"].as_array_mut().unwrap().push(json!({
            "id": 9, "kind": "apns", "label": "Late", "added_at": 1796200000000u64,
            "last_sent_at": null, "failing": false
        }));
        fake.after_write("POST /api/push/settings", "/api/push", first.to_string());
        fake.answer_writes(200, r#"{"ok":true}"#);
        fake.hold_reads("/api/push");
        click(&mut rt, "notifications-switch-replies");
        crate::ui_tests::until(
            &mut rt,
            |st| matches!(st.top(), Screen::Notifications(n) if !n.busy),
        );
        // The second switch is saving when the first save's read lands.
        fake.hold_writes();
        click(&mut rt, "notifications-switch-alerts");
        fake.release_reads();
        crate::ui_tests::until(&mut rt, |st| st.settings_landed == st.settings_read);
        let (devices, pending) = crate::ui_tests::read(&mut rt, |st| match st.top() {
            Screen::Notifications(n) => (
                n.push.as_ref().unwrap().devices.len(),
                n.pending.map(|s| s.alerts),
            ),
            _ => unreachable!("still on the sheet"),
        });
        assert_eq!(
            (devices, pending),
            (3, Some(false)),
            "the read left the sheet as it was"
        );
        let mut last = first.clone();
        last["settings"]["alerts"] = json!(false);
        fake.serve("/api/push", last.to_string());
        fake.release_writes();
        settled(&mut rt);
        assert_eq!(alerts_and_pending(&mut rt), (Some(false), None));
        assert!(
            has(&rt, "notifications-device-9"),
            "the read after the second save landed"
        );
    }

    #[test]
    fn remove_takes_the_device_away_by_its_id() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        let mut after = push_on();
        after["devices"]
            .as_array_mut()
            .unwrap()
            .retain(|d| d["id"] != 2);
        fake.after_write(
            "DELETE /api/push/subscriptions/2",
            "/api/push",
            after.to_string(),
        );
        fake.answer_writes(200, r#"{"ok":true,"text":"The device is removed"}"#);
        click(&mut rt, "notifications-remove-2");
        settled(&mut rt);
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(written[0].0, Method::Delete);
        assert_eq!(written[0].1, format!("{KEPT}/api/push/subscriptions/2"));
        let shown = texts(&rt);
        assert!(
            shown.contains(&"The device is removed".to_owned()),
            "{shown:?}"
        );
        assert!(!shown.contains(&"Mac, Safari".to_owned()), "{shown:?}");
        assert!(!has(&rt, "notifications-remove-2"));
    }

    #[test]
    fn send_a_test_says_what_the_console_answered() {
        let fake = Arc::new(Fake::console());
        let mut rt = sheet(&fake, &push_on());
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"A test is on its way to every device"}"#,
        );
        click(&mut rt, "notifications-test");
        settled(&mut rt);
        let written = fake.written();
        assert_eq!(written.len(), 1, "{written:?}");
        assert_eq!(
            (&written[0].0, written[0].1.as_str()),
            (&Method::Json, format!("{KEPT}/api/push/test").as_str())
        );
        assert!(texts(&rt).contains(&"A test is on its way to every device".to_owned()));
    }

    #[test]
    fn with_no_device_the_sheet_says_so_and_sends_no_test() {
        let fake = Arc::new(Fake::console());
        let mut push = push_on();
        push["devices"] = json!([]);
        let mut rt = sheet(&fake, &push);
        assert!(texts(&rt).contains(&"No device has notifications on.".to_owned()));
        click(&mut rt, "notifications-test");
        settled(&mut rt);
        assert!(
            fake.written().is_empty(),
            "a disabled Send a test sends nothing"
        );
    }

    #[test]
    fn while_push_to_the_app_is_off_its_devices_are_not_listed() {
        let fake = Arc::new(Fake::console());
        let mut push = push_on();
        push["app_off"] = json!("Push to the app is off: set apns_topic in [console]");
        let rt = sheet(&fake, &push);
        let shown = texts(&rt);
        assert!(shown.contains(&"Push to the app is off: set apns_topic in [console]".to_owned()));
        assert!(
            shown.contains(&"iPhone, Safari".to_owned()),
            "the pages stay listed"
        );
        assert!(
            !has(&rt, "notifications-remove-3"),
            "the app's device is not listed"
        );
        assert!(!shown.contains(&"Turn on notifications".to_owned()));
    }
}
