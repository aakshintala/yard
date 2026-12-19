//! `GET /api/push`: what the notification sheet draws, whether push to the app is off and why,
//! the four switches and the devices (app.md, Notifications; console-api.md, GET /api/push).
//! `POST /api/push/subscriptions` sends this device's push address, with its notification key
//! where it has one, and `DELETE /api/push/subscriptions/{id}` takes any device away.
//! `POST /api/push/settings` saves the switches and `POST /api/push/test` sends a test.

use serde::Deserialize;
use serde_json::json;

use super::picture::{WriteError, read_reply, write};
use super::{Fetch, Method, ReadError};

/// The APNs environment the app's address belongs to: the app is signed for development.
pub const ENVIRONMENT: &str = "sandbox";

/// Sends this device's push address, `token` in hex, under `label`, and gives the id the console
/// keeps it under (`None` when the answer names none). `key` is the public half of the device's
/// notification key (`platform::notify::key`); with none the field is left out, which clears any
/// key the console kept, so the device gets the role-only line.
pub fn subscribe(
    fetch: &dyn Fetch,
    origin: &str,
    token: &str,
    label: &str,
    key: Option<&str>,
) -> Result<Option<u64>, WriteError> {
    let url = format!("{origin}/api/push/subscriptions");
    let mut body = json!({
        "kind": "apns",
        "token": token,
        "environment": ENVIRONMENT,
        "label": label,
    });
    if let Some(key) = key {
        body["key"] = json!(key);
    }
    let body = body.to_string();
    let answer = fetch
        .send(Method::Json, &url, body.as_bytes())
        .map_err(|_| WriteError::NoAnswer)?;
    let id = serde_json::from_str::<serde_json::Value>(&answer.body)
        .ok()
        .and_then(|v| v.get("id")?.as_u64());
    read_reply(answer).map(|_| id)
}

/// Takes the device kept under `id` away. A console that has no such device (404 `not_found`)
/// has what was asked, so that is `Ok`; any other refusal is not.
pub fn remove(fetch: &dyn Fetch, origin: &str, id: u64) -> Result<(), WriteError> {
    let url = format!("{origin}/api/push/subscriptions/{id}");
    match write(fetch, Method::Delete, &url, &[]) {
        Ok(_) => Ok(()),
        Err(WriteError::Refused(why)) if why == "not_found" => Ok(()),
        Err(e) => Err(e),
    }
}

/// Saves the four switches, `POST /api/push/settings`.
pub fn save(fetch: &dyn Fetch, origin: &str, switches: &Switches) -> Result<String, WriteError> {
    let url = format!("{origin}/api/push/settings");
    let body = serde_json::to_vec(switches).expect("four booleans");
    write(fetch, Method::Json, &url, &body).map(|w| w.text)
}

/// Sends one notification to every listed device, `POST /api/push/test`.
pub fn test(fetch: &dyn Fetch, origin: &str) -> Result<String, WriteError> {
    let url = format!("{origin}/api/push/test");
    write(fetch, Method::Json, &url, b"{}").map(|w| w.text)
}

/// `GET <origin>/api/push`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Push, ReadError> {
    super::read(fetch, &format!("{origin}/api/push"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Push {
    /// "Push to the app is off: set <names> in [console]", or why the key file was refused, as
    /// `yardd` words it; `None` while push to the app is set up.
    #[serde(default)]
    pub app_off: Option<String>,
    /// `app_off` is the key file refused.
    #[serde(default)]
    pub app_key_refused: bool,
    /// The four switches.
    #[serde(default)]
    pub settings: Switches,
    /// Every device notifications go to, the installed console's and the app's.
    #[serde(default)]
    pub devices: Vec<Device>,
}

/// What sends a notification: a permission card, a thread entering Needs you, an alert, and
/// every reply in the owner's threads. The first three start on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, serde::Serialize)]
pub struct Switches {
    pub permission: bool,
    pub needs_you: bool,
    pub alerts: bool,
    pub replies: bool,
}

impl Default for Switches {
    fn default() -> Switches {
        Switches {
            permission: true,
            needs_you: true,
            alerts: true,
            replies: false,
        }
    }
}

/// One device notifications go to.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Device {
    pub id: u64,
    /// `web` for an installed console, `apns` for the Yard app.
    pub kind: String,
    pub label: String,
    /// When a notification last reached its push service, in ms.
    #[serde(default)]
    pub last_sent_at: Option<i64>,
    /// Its sends are failing and being retried.
    #[serde(default)]
    pub failing: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    #[test]
    fn push_reads_app_off_and_null_as_on() {
        let fake = Fake::console();
        let origin = "https://yard.example.ts.net";
        let off = "Push to the app is off: the key file can be read by others";
        fake.serve(
            "/api/push",
            format!(r#"{{"app_off":"{off}","app_key_refused":true,"devices":[]}}"#),
        );
        let p = get(&fake, origin).unwrap();
        assert_eq!(fake.asked(), [format!("{origin}/api/push")]);
        assert_eq!(p.app_off.as_deref(), Some(off));
        assert!(p.app_key_refused);
        fake.serve(
            "/api/push",
            r#"{"app_off":null,"app_key_refused":false,"devices":[]}"#,
        );
        assert_eq!(get(&fake, origin).unwrap().app_off, None);
    }

    #[test]
    fn push_reads_the_switches_and_devices_of_the_fixture() {
        let p: Push = serde_json::from_str(crate::fixtures::push::PUSH).unwrap();
        assert_eq!(
            p.settings,
            Switches {
                permission: true,
                needs_you: true,
                alerts: true,
                replies: false
            }
        );
        assert_eq!(p.devices.len(), 2);
        assert_eq!(p.devices[0].label, "iPhone, Safari");
        assert_eq!(p.devices[0].last_sent_at, Some(1796213400000));
        assert!(p.devices[1].failing && p.devices[1].last_sent_at.is_none());
    }

    #[test]
    fn the_switches_are_saved_whole_and_a_test_is_sent() {
        let fake = Fake::console();
        fake.answer_writes(
            200,
            r#"{"ok":true,"text":"A test is on its way to every device"}"#,
        );
        let on = Switches {
            permission: false,
            needs_you: true,
            alerts: true,
            replies: true,
        };
        save(&fake, "http://yard", &on).unwrap();
        assert_eq!(
            test(&fake, "http://yard").unwrap(),
            "A test is on its way to every device"
        );
        let written = fake.written();
        assert_eq!(written[0].1, "http://yard/api/push/settings");
        let body: serde_json::Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(
            body,
            json!({"permission":false,"needs_you":true,"alerts":true,"replies":true})
        );
        assert!(matches!(written[1].0, Method::Json));
        assert_eq!(written[1].1, "http://yard/api/push/test");
    }

    #[test]
    fn a_device_is_sent_with_its_address_and_label_and_removed_by_its_id() {
        let fake = Fake::console();
        fake.answer_writes(
            200,
            r#"{"ok":true,"id":7,"text":"Notifications are on for this device"}"#,
        );
        assert_eq!(
            subscribe(&fake, "http://yard", "0aff", "Mac mini", None),
            Ok(Some(7))
        );
        remove(&fake, "http://yard", 7).unwrap();
        let written = fake.written();
        assert!(matches!(written[0].0, Method::Json));
        assert_eq!(written[0].1, "http://yard/api/push/subscriptions");
        let body: serde_json::Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(
            body,
            json!({"kind":"apns","token":"0aff","environment":"sandbox","label":"Mac mini"})
        );
        assert!(matches!(written[1].0, Method::Delete));
        assert_eq!(written[1].1, "http://yard/api/push/subscriptions/7");
    }

    #[test]
    fn a_device_with_a_notification_key_sends_it_as_key() {
        let fake = Fake::console();
        fake.answer_writes(200, r#"{"ok":true,"id":8}"#);
        assert_eq!(
            subscribe(&fake, "http://yard", "0aff", "iPhone", Some("BAAA")),
            Ok(Some(8))
        );
        let body: serde_json::Value = serde_json::from_slice(&fake.written()[0].2).unwrap();
        assert_eq!(
            body,
            json!({"kind":"apns","token":"0aff","environment":"sandbox","label":"iPhone","key":"BAAA"})
        );
    }

    #[test]
    fn a_device_the_console_does_not_have_is_removed_and_any_other_refusal_is_not() {
        let fake = Fake::console();
        fake.answer_writes(404, r#"{"error":"not_found"}"#);
        assert_eq!(remove(&fake, "http://yard", 7), Ok(()));
        fake.answer_writes(500, r#"{"error":"store"}"#);
        assert_eq!(
            remove(&fake, "http://yard", 7),
            Err(WriteError::Refused("store".into()))
        );
    }

    #[test]
    fn a_refused_device_gives_the_console_s_reason() {
        let fake = Fake::console();
        fake.answer_writes(400, r#"{"error":"bad_token","detail":"token is not hex"}"#);
        assert_eq!(
            subscribe(&fake, "http://yard", "zz", "Mac", None),
            Err(WriteError::Refused("token is not hex".into()))
        );
    }
}
