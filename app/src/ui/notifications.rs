//! Notifications, opened from Settings while push to the app is off (app.md, Notifications):
//! the line `yardd` sends in `app_off`, as sent, in place of the device list. The sheet with its
//! switches and devices is t-306's; while push to the app is on, the row opens a stub.

use rune::{El, col};
use rune_kit::Kit;

use super::Device;
use super::settings::{head, note};

pub struct Notifications {
    /// `GET /api/push`'s `app_off`.
    pub off: String,
}

pub fn view(n: &Notifications, k: &Kit, back: bool, _device: &Device) -> El {
    col()
        .key("notifications")
        .w_full()
        .h_full()
        .child(head("Notifications", back, k))
        .child(note(n.off.clone(), k).key("notifications-off"))
}
