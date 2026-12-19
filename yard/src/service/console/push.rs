//! Notifications, as the console serves them (`docs/design/console-api.md`,
//! Amendment 2026-12-05 (9), ticket 36): the devices, the four switches and
//! "Send a test". The sending is [`crate::push`].

use serde::Deserialize;
use serde_json::{Value, json};

use super::{Answer, Console, Request, passkey, writes};
use crate::push::{LABEL_MAX_CHARS, PushKey, apns, binding, check_endpoint, device_keys, key_path};
use crate::store::{OWNER, PushSwitches, Store, format_stamp};

/// `GET`: the public key, the switches and the devices.
pub const PUSH: &str = "/api/push";
/// `POST`: subscribe a device. `DELETE .../{id}`: remove one.
pub const SUBSCRIPTIONS: &str = "/api/push/subscriptions";
/// `POST`: send one notification to every device.
pub const TEST: &str = "/api/push/test";
/// `POST`: set the four switches.
pub const SETTINGS: &str = "/api/push/settings";
/// The header a console's poll carries while its page is in view.
pub const VISIBLE_HEADER: &str = "x-yard-visible";

/// Whether `path` is one of the notification routes.
pub fn routed(path: &str) -> bool {
    [PUSH, SUBSCRIPTIONS, TEST, SETTINGS].contains(&path) || device_of(path).is_some()
}

fn device_of(path: &str) -> Option<i64> {
    path.strip_prefix(SUBSCRIPTIONS)?
        .strip_prefix('/')?
        .parse()
        .ok()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Subscription {
    endpoint: String,
    keys: Keys,
    label: String,
}

/// The Yard app's form: its push token and the push host's environment
/// (app.md, Server).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AppSubscription {
    #[allow(dead_code)]
    kind: String,
    token: String,
    environment: String,
    label: String,
    /// The device's P-256 public key, raw X9.63 in base64 (app.md,
    /// Encrypted notifications): the title is encrypted to it.
    #[serde(default)]
    key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keys {
    p256dh: String,
    auth: String,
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
                _ => match json_body::<PushSwitches>(request) {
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
            let devices: Vec<Value> = store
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

    /// `POST /api/push/subscriptions`: 409 `contact` while `push_contact`
    /// is unset, 400 `host` for an endpoint the rules refuse.
    fn subscribe(&self, by: &passkey::Admitted, request: &Request<'_>) -> Answer {
        let app = json_body::<Value>(request).is_ok_and(|body| body["kind"] == "apns");
        if app {
            return self.subscribe_app(by, request);
        }
        let subscription = match json_body::<Subscription>(request) {
            Ok(subscription) => subscription,
            Err(refusal) => return refusal.answer(),
        };
        let config = self.config.get();
        let console = config.console.as_ref();
        if console
            .and_then(|console| console.push_contact.as_ref())
            .is_none()
        {
            return writes::Refusal::coded(
                409,
                "contact",
                "notifications need [console] push_contact, which the owner sets",
            )
            .answer();
        }
        let hosts = console.map_or(&[][..], |console| &console.push_hosts[..]);
        if let Err(why) = check_endpoint(&subscription.endpoint, hosts) {
            return writes::Refusal::coded(400, "host", &why).answer();
        }
        if let Err(why) = device_keys(&subscription.keys.p256dh, &subscription.keys.auth) {
            return writes::Refusal::new(400, why).answer();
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
            let id = store.add_push_device(
                &subscription.endpoint,
                &subscription.keys.p256dh,
                &subscription.keys.auth,
                label,
                &bound_to,
                OWNER,
            )?;
            Ok(json!({ "ok": true, "id": id, "text": "Notifications are on for this device" }))
        })
    }

    /// `POST /api/push/subscriptions` with `"kind": "apns"`: the Yard app
    /// on a device. It needs no `push_contact`, which goes only to the Web
    /// Push services. The token is in no answer, log or event.
    fn subscribe_app(&self, by: &passkey::Admitted, request: &Request<'_>) -> Answer {
        let subscription = match json_body::<AppSubscription>(request) {
            Ok(subscription) => subscription,
            Err(refusal) => return refusal.answer(),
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
            let key = PushKey::open(&key_path(&self.config.get())).map_err(|error| {
                eprintln!("yardd: console {SUBSCRIPTIONS}: the push key: {error}");
                writes::Refusal::new(500, "the push key could not be read")
            })?;
            let bound_to = binding(&self.config.get(), &key);
            let id = store.add_apns_device(
                &subscription.token.to_ascii_lowercase(),
                &subscription.environment,
                subscription.key.as_deref().map(str::trim),
                label,
                &bound_to,
                OWNER,
            )?;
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
fn json_body<T: serde::de::DeserializeOwned>(request: &Request<'_>) -> Result<T, writes::Refusal> {
    require_json(request)?;
    serde_json::from_slice(request.body)
        .map_err(|error| writes::Refusal::new(400, error.to_string()))
}
