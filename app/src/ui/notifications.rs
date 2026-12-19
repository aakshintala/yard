//! Notifications, opened from Settings (app.md, Notifications). While push to the app is off: the
//! line `yardd` sends in `app_off`, as sent. While it is on: this device's notifications, from
//! `notify::Status`: "Turn on notifications", which shows the system's prompt once; "Notifications
//! are off in system settings" with "Open settings" once refused or turned off there; the line the
//! console answered once the address is sent. On a Mac whose Rune pin lacks the push hook (`MAC_HOOKS`),
//! it says "Push to this Mac waits on a Rune update" in their place. The sheet's switches, label
//! field and device list are t-306's.

use rune::{El, col, row};
use rune_kit::{ButtonVariant, Kit};

use super::Device;
use super::notify::{self, Status};
use super::settings::{head, note};
use crate::platform::notify::Allowed;

pub struct Notifications {
    /// `GET /api/push`'s `app_off`.
    pub off: Option<String>,
    /// This device's notifications.
    pub status: Status,
}

pub fn view(n: &Notifications, k: &Kit, back: bool, _device: &Device) -> El {
    let mut out = col()
        .key("notifications")
        .w_full()
        .h_full()
        .child(head("Notifications", back, k));
    if let Some(off) = &n.off {
        return out.child(note(off.clone(), k).key("notifications-off"));
    }
    let s = &n.status;
    if s.waits {
        return out.child(note(crate::platform::notify::WAITS, k).key("notifications-line"));
    }
    let press = |words: &str, key: &str, go: fn(&mut super::State)| {
        row().px(16.0).pt(12.0).child(
            super::wrapping(words.to_owned(), k, |b| {
                b.variant(ButtonVariant::Contrast).disabled(s.asking).on_press(go)
            })
            .key(key.to_owned()),
        )
    };
    out = match s.allowed {
        Some(Allowed::Off) => out
            .child(note("Notifications are off in system settings", k).key("notifications-line"))
            .child(press("Open settings", "notifications-settings", notify::open_settings)),
        Some(Allowed::Unavailable) => {
            out.child(note("This build of the app can not show notifications", k).key("notifications-line"))
        }
        Some(Allowed::Yes) => out.child(
            note(s.line.clone().unwrap_or_else(|| "Turning on notifications".into()), k)
                .key("notifications-line"),
        ),
        None | Some(Allowed::NotAsked) => out.child(press("Turn on notifications", "notifications-turn-on", notify::ask)),
    };
    out
}
