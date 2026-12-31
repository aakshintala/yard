//! Notifications, as the console serves them (`docs/design/console-api.md`,
//! Amendment 2026-12-05 (9), ticket 36): the devices, the three switches,
//! "Send a test" and what waits for an open app. The sending is [`crate::push`].

use serde::Deserialize;
use serde_json::{Value, json};

use super::http::query_of;
use super::{Answer, Console, Request, passkey, writes};
use crate::push::{LABEL_MAX_CHARS, PushKey, apns, binding, key_path};
use crate::store::{OWNER, PushSwitches, Store, format_stamp};

/// `GET`: the public key, the switches and the devices.
pub(crate) const PUSH: &str = "/api/push";
/// `POST`: subscribe the Yard app on a device. `DELETE .../{id}`: remove a
/// device.
pub(crate) const SUBSCRIPTIONS: &str = "/api/push/subscriptions";
/// `POST`: send one notification to every device.
pub(crate) const TEST: &str = "/api/push/test";
/// `POST`: set the three switches.
pub(crate) const SETTINGS: &str = "/api/push/settings";
/// `GET`: what waits for an open app's device.
pub(crate) const WAITING: &str = "/api/push/waiting";
/// The header a console's poll carries while its page is in view.
pub(crate) const VISIBLE_HEADER: &str = "x-yard-visible";

/// Whether `path` is one of the notification routes.
pub(crate) fn routed(path: &str) -> bool {
    [PUSH, SUBSCRIPTIONS, TEST, SETTINGS, WAITING].contains(&path) || device_of(path).is_some()
}

fn device_of(path: &str) -> Option<i64> {
    path.strip_prefix(SUBSCRIPTIONS)?
        .strip_prefix('/')?
        .parse()
        .ok()
}

/// The Yard app's form: its push token and the push host's environment
/// (app.md, Server).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppSubscription {
    /// Checked before this struct is read; kept so unknown fields stay refused.
    #[serde(rename = "kind")]
    _kind: String,
    token: String,
    environment: String,
    label: String,
    /// The device's P-256 public key, raw X9.63 in base64 (app.md,
    /// Encrypted notifications): the title is encrypted to it.
    #[serde(default)]
    key: Option<String>,
}

/// An open app's form: the 32 random bytes it made once, in lower-case hex.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenApp {
    #[serde(rename = "kind")]
    _kind: String,
    token: String,
    label: String,
}

fn not_allowed(allow: &'static str) -> Answer {
    let mut answer = Answer::error(405, true);
    answer.allow = Some(allow);
    answer
}

impl Console {
    /// A signed-in console's poll that names its subscription while in
    /// view: that device is sent nothing for [`crate::push::IN_VIEW`].
    pub(super) fn in_view(&self, request: &Request<'_>) {
        let Some(device) = request.visible.and_then(|id| id.trim().parse::<i64>().ok()) else {
            return;
        };
        let signed_in = Store::open_configured(&self.config.get(), self.clock.clone())
            .and_then(|store| self.signed_in(&store, request));
        if matches!(signed_in, Ok(true)) {
            self.shared.push.seen(device, self.clock.monotonic());
        }
    }

    /// The notification routes. `by` is there only for a write past the
    /// tiers.
    pub(super) fn push(&self, request: &Request<'_>, by: Option<&passkey::Admitted>) -> Answer {
        let path = request.path;
        let read = request.method == "GET" || request.method == "HEAD";
        match (path, by, request.method) {
            (PUSH, _, _) if read => self.push_read(),
            (PUSH, _, _) => not_allowed("GET, HEAD"),
            (WAITING, _, _) if read => self.waiting(request),
            (WAITING, _, _) => not_allowed("GET, HEAD"),
            (_, Some(by), "DELETE") if device_of(path).is_some() => {
                let id = device_of(path).unwrap_or_default();
                self.push_write(by, |store| {
                    if !store.remove_push_device(id, OWNER, "owner")? {
                        return Err(writes::Refusal::new(404, "not_found"));
                    }
                    Ok(json!({ "ok": true, "text": "The device is removed" }))
                })
            }
            _ if device_of(path).is_some() => not_allowed("DELETE"),
            (_, Some(by), "POST") => match path {
                SUBSCRIPTIONS => self.subscribe(by, request),
                TEST => match require_json(request) {
                    Ok(()) => self.push_write(by, |_| {
                        self.shared.push.ask_test();
                        Ok(json!({ "ok": true, "text": "A test is on its way to every device" }))
                    }),
                    Err(refusal) => refusal.answer(),
                },
                _ => match switches_body(request) {
                    Ok(switches) => self.push_write(by, |store| {
                        store.set_push_switches(switches)?;
                        Ok(json!({ "ok": true, "settings": switches }))
                    }),
                    Err(refusal) => refusal.answer(),
                },
            },
            _ => not_allowed("POST"),
        }
    }

    /// `GET /api/push`. The private half of the key is never in it.
    fn push_read(&self) -> Answer {
        let key = match PushKey::open(&key_path(&self.config.get())) {
            Ok(key) => key,
            Err(error) => {
                eprintln!("yardd: console {PUSH}: the push key: {error}");
                return Answer::error(500, true);
            }
        };
        let contact = self
            .config
            .get()
            .console
            .as_ref()
            .is_some_and(|console| console.push_contact.is_some());
        // Why push to the app is off: the unset settings by name, or the
        // key file refused. Never the key's path, contents or a token.
        let app_off = apns::off(&self.config.get());
        self.read(PUSH, |store| {
            let mut devices: Vec<Value> = store
                .push_devices()?
                .into_iter()
                .map(|device| {
                    json!({
                        "id": device.id,
                        "kind": device.kind,
                        "label": device.label,
                        "added_at": device.added_at.0,
                        "last_sent_at": device.last_sent_at.map(|at| at.0),
                        "failing": device.failing_since.is_some(),
                    })
                })
                .collect();
            devices.extend(store.app_notification_devices()?.into_iter().map(|device| {
                json!({
                    "id": device.id,
                    "kind": "app",
                    "label": device.label,
                    "added_at": device.added_at.0,
                    "last_sent_at": device.last_sent_at.map(|at| at.0),
                    "failing": false,
                })
            }));
            devices.sort_by_key(|device| device["added_at"].as_i64());
            Ok(Some(json!({
                "public_key": key.public(),
                "key_fingerprint": key.fingerprint(),
                "key_made_at": format_stamp(key.made_at()),
                "contact": contact,
                "app_off": app_off.as_ref().map(|(line, _)| line),
                "app_key_refused": app_off.as_ref().is_some_and(|(_, refused)| *refused),
                "settings": store.push_switches()?,
                "devices": devices,
            })))
        })
    }

    /// `GET /api/push/waiting?device=<id>&after=<n>`, for the owner's
    /// session alone: the words are not sealed, so the reader's role token is
    /// refused.
    fn waiting(&self, request: &Request<'_>) -> Answer {
        let store = match Store::open_configured(&self.config.get(), self.clock.clone()) {
            Ok(store) => store,
            Err(error) => return writes::Refusal::from(error).answer(),
        };
        match self.signed_in(&store, request) {
            Ok(true) => {}
            Ok(false) => {
                return writes::Refusal::coded(403, "forbidden", "only the owner's session")
                    .answer();
            }
            Err(error) => return writes::Refusal::from(error).answer(),
        }
        let (mut device, mut after) = (None, None);
        for pair in query_of(request.target)
            .split('&')
            .filter(|p| !p.is_empty())
        {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let slot = match name {
                "device" => &mut device,
                "after" => &mut after,
                _ => continue,
            };
            match value.parse::<i64>() {
                Ok(number) => *slot = Some(number),
                Err(_) => {
                    return writes::Refusal::new(400, format!("{name} is a number")).answer();
                }
            }
        }
        let Some(device) = device else {
            return writes::Refusal::new(400, "name the device: device=<id>").answer();
        };
        // One snapshot: a device removed meanwhile is never an empty queue.
        let page = store.reading(|| {
            let devices = store.app_notification_devices()?;
            if !devices.iter().any(|held| held.id == device) {
                return Ok(None);
            }
            store.waiting_app_notifications(device, after).map(Some)
        });
        let page = match page {
            Ok(Some(page)) => page,
            Ok(None) => return writes::Refusal::new(404, "not_found").answer(),
            Err(error) => return writes::Refusal::from(error).answer(),
        };
        let notifications: Vec<Value> = page
            .rows
            .into_iter()
            .map(|row| {
                json!({
                    "n": row.id,
                    "title": row.content.title,
                    "subtitle": row.content.subtitle,
                    "body": row.content.body,
                    "thread": row.content.thread,
                    "confirm": row.content.record,
                })
            })
            .collect();
        Answer::json(
            200,
            &json!({ "last": page.last, "notifications": notifications }),
        )
    }

    /// `POST /api/push/subscriptions` with `"kind": "app"`. It needs no
    /// Apple setting, no contact and no push key. The token is in no answer,
    /// log or event.
    fn register_app(&self, by: &passkey::Admitted, body: Value) -> Answer {
        let app = match serde_json::from_value::<OpenApp>(body) {
            Ok(app) => app,
            Err(error) => return writes::Refusal::new(400, error.to_string()).answer(),
        };
        let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
        if app.token.len() != 64 || !app.token.bytes().all(hex) {
            return writes::Refusal::coded(400, "token", "token is 64 lower-case hex digits")
                .answer();
        }
        let label = match label_of(&app.label) {
            Ok(label) => label,
            Err(refusal) => return refusal.answer(),
        };
        self.push_write(by, |store| {
            let credential = by.credential(store)?;
            let id = store.add_app_notification_device(&app.token, label)?;
            store.bind_app_notification_device(id, credential, OWNER)?;
            Ok(json!({ "ok": true, "id": id, "text": "Notifications are on for this device" }))
        })
    }

    /// `POST /api/push/subscriptions`: the Yard app on a device, `"kind":
    /// "apns"`, or an open one, `"app"`. The page's Web Push form is gone with the page (t-1129): any
    /// other kind is refused 400. The token is in no answer, log or event.
    fn subscribe(&self, by: &passkey::Admitted, request: &Request<'_>) -> Answer {
        // The kind is checked before the app's fields, so the page's old
        // form (no kind) and any other kind get `kind`, not a serde error.
        let body = match json_body::<Value>(request) {
            Ok(body) => body,
            Err(refusal) => return refusal.answer(),
        };
        match body.get("kind").and_then(Value::as_str) {
            Some("apns") => {}
            Some("app") => return self.register_app(by, body),
            _ => return writes::Refusal::coded(400, "kind", "kind is apns or app").answer(),
        }
        let subscription = match serde_json::from_value::<AppSubscription>(body) {
            Ok(subscription) => subscription,
            Err(error) => return writes::Refusal::new(400, error.to_string()).answer(),
        };
        if let Err(why) = apns::check_token(&subscription.token) {
            return writes::Refusal::new(400, why).answer();
        }
        if apns::host_for(&subscription.environment).is_none() {
            return writes::Refusal::new(400, "environment is sandbox or production").answer();
        }
        if let Some(key) = &subscription.key
            && let Err(why) = apns::check_key(key)
        {
            return writes::Refusal::coded(400, "key", &why).answer();
        }
        let label = match label_of(&subscription.label) {
            Ok(label) => label,
            Err(refusal) => return refusal.answer(),
        };
        self.push_write(by, |store| {
            // Read inside the write transaction, so a rotation cannot land
            // between reading the key and storing the device.
            let key = PushKey::open(&key_path(&self.config.get())).map_err(|error| {
                eprintln!("yardd: console {SUBSCRIPTIONS}: the push key: {error}");
                writes::Refusal::new(500, "the push key could not be read")
            })?;
            let bound_to = binding(&self.config.get(), &key);
            let credential = by.credential(store)?;
            let id = store.add_apns_device(
                &subscription.token.to_ascii_lowercase(),
                &subscription.environment,
                subscription.key.as_deref().map(str::trim),
                label,
                &bound_to,
                OWNER,
            )?;
            store.bind_push_device(id, credential)?;
            Ok(json!({ "ok": true, "id": id, "text": "Notifications are on for this device" }))
        })
    }

    fn push_write(
        &self,
        by: &passkey::Admitted,
        write: impl FnOnce(&Store) -> Result<Value, writes::Refusal>,
    ) -> Answer {
        let done = Store::open_configured(&self.config.get(), self.clock.clone())
            .map_err(writes::Refusal::from)
            .and_then(|store| by.run(&store, || Ok((write(&store)?, None))));
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }
}

/// A device's label, trimmed: one line of 1 to [`LABEL_MAX_CHARS`].
fn label_of(label: &str) -> Result<&str, writes::Refusal> {
    let label = label.trim();
    if label.is_empty()
        || label.chars().count() > LABEL_MAX_CHARS
        || label.contains(char::is_control)
    {
        return Err(writes::Refusal::new(
            400,
            format!("label is one line of 1 to {LABEL_MAX_CHARS} characters"),
        ));
    }
    Ok(label)
}

/// 415 unless the request is sent as `application/json`: every write is
/// (console-api.md, Write endpoints).
fn require_json(request: &Request<'_>) -> Result<(), writes::Refusal> {
    let json = request
        .content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"));
    match json {
        true => Ok(()),
        false => Err(writes::Refusal::new(
            415,
            "send the body as Content-Type: application/json",
        )),
    }
}

/// The request's JSON body as `T`: 415 when it is not sent as JSON, 400
/// when it does not parse.
/// The body of `POST /api/push/settings`. A `permission` field, which a
/// client from before t-1184 still sends, is dropped unread: that switch is
/// gone. Any other field not a switch is refused.
fn switches_body(request: &Request<'_>) -> Result<PushSwitches, writes::Refusal> {
    let mut body: serde_json::Value = json_body(request)?;
    if let Some(fields) = body.as_object_mut() {
        fields.remove("permission");
    }
    serde_json::from_value(body).map_err(|error| writes::Refusal::new(400, error.to_string()))
}

fn json_body<T: serde::de::DeserializeOwned>(request: &Request<'_>) -> Result<T, writes::Refusal> {
    require_json(request)?;
    serde_json::from_slice(request.body)
        .map_err(|error| writes::Refusal::new(400, error.to_string()))
}
