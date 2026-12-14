//! `GET /api/push`.

pub const PUSH: &str = fixture!("push.json");
/// Push to the app is off: `app_off` names the unset settings, and a device is listed.
pub const PUSH_OFF: &str = fixture!("push-off.json");

pub fn serve(path: &str) -> Option<&'static str> {
    (path == "/api/push").then_some(PUSH)
}
