//! Notifications through a socket (console-api.md, Amendment 2026-12-05
//! (9), ticket 36): the app's subscription writes, the switches, "Send a test",
//! the in-view header, the trouble line, and a push service that never
//! answers.

use std::sync::{Mutex, mpsc};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use web_push_native::p256;

use super::passkey::{Authenticator, enrolled_in};
use super::*;
use crate::push::{Answer as Sent, Hub, Pusher, Transport};

const CONTACT: &str =
    "\n[console]\nlisten = \"127.0.0.1:7878\"\npush_contact = \"mailto:ops@example.com\"\n";

/// A signed-in console whose `push_contact` is set, or not.
fn console(name: &str, contact: bool) -> (World, Authenticator) {
    let more = if contact { CONTACT } else { "" };
    enrolled_in(world_at(
        name,
        Duration::from_secs(5),
        None,
        Some(false),
        more,
    ))
}

/// `method` to `path` in `session` with `extra` header lines and `body`:
/// the status and the reply's body.
fn call(
    world: &World,
    session: &str,
    method: &str,
    path: &str,
    extra: &str,
    body: &str,
) -> (String, String) {
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nOrigin: http://localhost:{port}\r\n\
         Cookie: yard_session={session}\r\n{extra}Content-Length: {length}\r\n\r\n{body}",
        addr = world.addr,
        port = world.addr.port(),
        length = body.len(),
    );
    let answer = send(world.addr, request.as_bytes());
    (status(&answer).to_string(), self::body(&answer).to_string())
}

fn write(world: &World, session: &str, path: &str, value: &Value) -> (String, Value) {
    let (code, reply) = call(
        world,
        session,
        "POST",
        path,
        "Content-Type: application/json\r\n",
        &value.to_string(),
    );
    (code, serde_json::from_str(&reply).unwrap_or(Value::Null))
}

fn read(world: &World, session: &str, path: &str) -> Value {
    let (code, reply) = call(world, session, "GET", path, "", "");
    assert_eq!(code, "200", "{path}: {reply}");
    serde_json::from_str(&reply).unwrap()
}

/// What the Yard app sends for device `n`.
fn app(n: u8) -> Value {
    json!({
        "kind": "apns",
        "token": format!("{n:02x}").repeat(32),
        "environment": "sandbox",
        "label": format!("Phone {n}"),
    })
}

/// What the page's Web Push form sent for device `n`, before the page went.
fn browser(n: u8, endpoint: &str) -> Value {
    let secret = p256::SecretKey::from_slice(&[n; 32]).unwrap();
    json!({
        "endpoint": endpoint,
        "keys": {
            "p256dh": URL_SAFE_NO_PAD.encode(secret.public_key().to_sec1_bytes()),
            "auth": URL_SAFE_NO_PAD.encode([n; 16]),
        },
        "label": format!("Phone {n}"),
    })
}

const ENDPOINT: &str = "https://web.push.apple.com/QGabc";

/// A browser device stored as the page's form stored one, under the current
/// key and origin: the sender still serves a row made before the page went.
fn web_device(world: &World, n: u8) -> i64 {
    let key = crate::push::PushKey::open(&crate::push::key_path(&world.config)).unwrap();
    let form = browser(n, ENDPOINT);
    world
        .store
        .add_push_device(
            ENDPOINT,
            form["keys"]["p256dh"].as_str().unwrap(),
            form["keys"]["auth"].as_str().unwrap(),
            &format!("Phone {n}"),
            &crate::push::binding(&world.config, &key),
            crate::store::OWNER,
        )
        .unwrap()
}

/// Re-registering from another passkey transfers the endpoint, so revoking
/// the former passkey does not silence the device.
#[test]
fn reregistering_moves_the_device_to_the_new_session_passkey() {
    let (world, phone) = console("push-transfer", true);
    let first = world.store.owner_credentials().unwrap()[0].id;
    let expires = Timestamp(world.store.now().0 + 60_000);
    world
        .store
        .new_enrolment("second", "laptop", expires, "admin")
        .unwrap();
    let second = world
        .store
        .finish_enrolment("second", "second", "{}", 0)
        .unwrap()
        .unwrap()
        .id;
    let session = "second-session";
    let hash = crate::service::owner::sha256_hex(session.as_bytes());
    world.store.new_session(&hash, second, expires).unwrap();
    let (_, original) = write(&world, &phone.session, "/api/push/subscriptions", &app(1));
    let (status, moved) = write(&world, session, "/api/push/subscriptions", &app(1));
    assert_eq!(status, "200");
    assert_eq!(original["id"], moved["id"]);
    let id = moved["id"].as_i64().unwrap();
    assert!(world.store.revoke_owner_credential(first, "admin").unwrap());
    assert!(world.store.push_device(id).unwrap().is_some());
    assert!(
        world
            .store
            .revoke_owner_credential(second, "admin")
            .unwrap()
    );
    assert!(world.store.push_device(id).unwrap().is_none());
}

/// A device is stored, listed and removed; each is audited.
#[test]
fn a_subscription_is_stored_listed_and_removed() {
    let (world, phone) = console("push-subscribe", true);
    let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &app(1));
    assert_eq!(code, "200", "{reply}");
    let id = reply["id"].as_i64().unwrap();
    let push = read(&world, &phone.session, "/api/push");
    assert_eq!(push["contact"], true);
    assert_eq!(push["devices"][0]["id"], id);
    assert_eq!(push["devices"][0]["label"], "Phone 1");
    assert_eq!(push["devices"][0]["failing"], false);
    assert_eq!(
        push["settings"],
        json!({ "needs_you": true, "alerts": true, "replies": false })
    );
    assert!(push["public_key"].as_str().unwrap().len() > 80);
    let (code, _) = call(
        &world,
        &phone.session,
        "DELETE",
        &format!("/api/push/subscriptions/{id}"),
        "",
        "",
    );
    assert_eq!(code, "200");
    assert_eq!(
        read(&world, &phone.session, "/api/push")["devices"],
        json!([])
    );
    let (code, _) = call(
        &world,
        &phone.session,
        "DELETE",
        &format!("/api/push/subscriptions/{id}"),
        "",
        "",
    );
    assert_eq!(code, "404");
    let actions: Vec<String> = world
        .store
        .audit_rows()
        .unwrap()
        .into_iter()
        .map(|(_, action, _)| action)
        .filter(|action| action.starts_with("push."))
        .collect();
    assert_eq!(actions, ["push.subscribed", "push.removed"]);
}

/// The page's Web Push form is refused with the page gone (t-1129), as is
/// a kind other than `apns` and a label over 40 characters; nothing is
/// stored.
#[test]
fn only_the_apps_form_is_taken() {
    let (world, phone) = console("push-kind", true);
    let (code, reply) = write(
        &world,
        &phone.session,
        "/api/push/subscriptions",
        &browser(1, ENDPOINT),
    );
    assert_eq!(code, "400", "{reply}");
    assert_eq!(reply["error"], "kind", "{reply}");
    let mut web = app(1);
    web["kind"] = json!("web");
    let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &web);
    assert_eq!(code, "400", "{reply}");
    assert_eq!(reply["error"], "kind", "{reply}");
    let mut long = app(1);
    long["label"] = json!("x".repeat(41));
    assert_eq!(
        write(&world, &phone.session, "/api/push/subscriptions", &long).0,
        "400"
    );
    assert!(world.store.push_devices().unwrap().is_empty());
}

/// An open app registers with no Apple setting, updates by its token, is
/// listed and tested, reads what waits for it, and is gone once removed or
/// once its passkey is revoked.
#[test]
fn an_open_app_registers_reads_what_waits_and_is_removed() {
    let (world, phone) = console("push-open-app", false);
    let session = &phone.session;
    let subscriptions = "/api/push/subscriptions";
    let token = "0f".repeat(32);
    let form = |token: &str, label: &str| json!({ "kind": "app", "token": token, "label": label });
    for bad in [token.to_uppercase(), "0f".repeat(31)] {
        let (code, reply) = write(&world, session, subscriptions, &form(&bad, "Laptop"));
        assert_eq!(code, "400", "{reply}");
        assert_eq!(reply["error"], "token", "{reply}");
    }
    let (code, reply) = write(&world, session, subscriptions, &form(&token, "Laptop"));
    assert_eq!(code, "200", "{reply}");
    let id = reply["id"].as_i64().unwrap();
    let (_, again) = write(&world, session, subscriptions, &form(&token, "Desk"));
    assert_eq!(again["id"], id);
    let push = read(&world, session, "/api/push");
    assert_eq!(push["devices"].as_array().unwrap().len(), 1);
    assert_eq!(push["devices"][0]["kind"], "app");
    assert_eq!(push["devices"][0]["label"], "Desk");
    assert!(!push.to_string().contains(&token));

    let waiting = format!("/api/push/waiting?device={id}");
    assert_eq!(
        read(&world, session, &waiting),
        json!({ "last": 0, "notifications": [] })
    );
    let mut pusher = Pusher::new(
        world.config.clone(),
        world.clock.clone(),
        world.shared.push.clone(),
        Arc::new(Kept::default()),
        &world.store,
    )
    .unwrap();
    assert_eq!(
        write(&world, session, "/api/push/test", &json!({})).0,
        "200"
    );
    pusher.tick(&world.store).unwrap();
    let got = read(&world, session, &format!("{waiting}&after=0"));
    let n = got["last"].as_i64().unwrap();
    assert_eq!(
        got["notifications"],
        json!([{
            "n": n, "title": "yard", "subtitle": null, "body": "Test notification",
            "thread": null, "confirm": null,
        }])
    );
    assert_eq!(
        read(&world, session, &waiting),
        json!({ "last": n, "notifications": [] })
    );
    let (code, _) = call(&world, session, "GET", "/api/push/waiting", "", "");
    assert_eq!(code, "400");

    let one = format!("{subscriptions}/{id}");
    assert_eq!(call(&world, session, "DELETE", &one, "", "").0, "200");
    let (code, reply) = call(&world, session, "GET", &waiting, "", "");
    assert_eq!(code, "404", "{reply}");
    assert!(reply.contains("not_found"), "{reply}");

    write(&world, session, subscriptions, &form(&token, "Laptop"));
    let credential = world.store.owner_credentials().unwrap()[0].id;
    assert!(
        world
            .store
            .revoke_owner_credential(credential, "admin")
            .unwrap()
    );
    assert!(world.store.app_notification_devices().unwrap().is_empty());
}

/// A label is up to 40 characters, not bytes (D-288-1): 40 of a letter
/// that takes two bytes is taken.
#[test]
fn a_label_is_counted_in_characters() {
    let (world, phone) = console("push-label", true);
    let mut wide = app(1);
    wide["label"] = json!("é".repeat(40));
    let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &wide);
    assert_eq!(code, "200", "{reply}");
    let mut empty = app(2);
    empty["label"] = json!("  ");
    assert_eq!(
        write(&world, &phone.session, "/api/push/subscriptions", &empty).0,
        "400"
    );
}

/// The read gives the key's fingerprint as `yardd` logs it, and when the
/// pair was made in RFC 3339 (D-288-1); the private half is not in it.
#[test]
fn the_read_gives_the_key_fingerprint_and_its_time() {
    let (world, phone) = console("push-fingerprint", false);
    let push = read(&world, &phone.session, "/api/push");
    let key = crate::push::PushKey::open(&crate::push::key_path(&world.config)).unwrap();
    let shown = push["key_fingerprint"].as_str().unwrap();
    assert_eq!(shown, key.fingerprint());
    let groups: Vec<&str> = shown.split(' ').collect();
    assert_eq!(groups.len(), 4, "{shown}");
    assert!(
        groups
            .iter()
            .all(|g| g.len() == 4 && g.bytes().all(|b| b.is_ascii_hexdigit())),
        "{shown}"
    );
    let public = URL_SAFE_NO_PAD
        .decode(push["public_key"].as_str().unwrap())
        .unwrap();
    let digest = ring::digest::digest(&ring::digest::SHA256, &public);
    let hex: String = digest.as_ref()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    assert_eq!(shown.replace(' ', ""), hex);
    assert_eq!(
        push["key_made_at"],
        json!(crate::store::format_stamp(key.made_at()))
    );
    assert!(
        crate::store::parse_stamp(push["key_made_at"].as_str().unwrap()).is_some(),
        "{push}"
    );
    assert!(push.get("fingerprint").is_none() && push.get("made_at").is_none());
}

/// The three switches are written and read back; an unknown one is refused,
/// and the `permission` an old client sends is dropped unread (t-1184).
#[test]
fn the_switches_are_written() {
    let (world, phone) = console("push-settings", true);
    let settings = json!({ "needs_you": false, "alerts": true, "replies": true });
    let (code, reply) = write(&world, &phone.session, "/api/push/settings", &settings);
    assert_eq!(code, "200", "{reply}");
    assert_eq!(
        read(&world, &phone.session, "/api/push")["settings"],
        settings
    );
    let old = json!({ "permission": false, "needs_you": true, "alerts": false, "replies": true });
    let (code, reply) = write(&world, &phone.session, "/api/push/settings", &old);
    assert_eq!(code, "200", "{reply}");
    assert_eq!(
        read(&world, &phone.session, "/api/push")["settings"],
        json!({ "needs_you": true, "alerts": false, "replies": true })
    );
    let (code, _) = write(
        &world,
        &phone.session,
        "/api/push/settings",
        &json!({ "loud": true }),
    );
    assert_eq!(code, "400");
}

/// A transport that keeps each endpoint and answers 201.
#[derive(Default)]
struct Kept(Mutex<Vec<String>>);

impl Transport for Kept {
    fn send(&self, request: ureq::http::Request<Vec<u8>>) -> Result<Sent, String> {
        self.0.lock().unwrap().push(request.uri().to_string());
        Ok(Sent {
            status: 201,
            retry_after: None,
        })
    }
}

/// "Send a test" reaches the sender through the shared hub, and a poll
/// with `X-Yard-Visible` marks only that device in view, only when signed
/// in.
#[test]
fn a_test_and_the_in_view_header_reach_the_sender() {
    let (world, phone) = console("push-hub", true);
    let id = web_device(&world, 1);
    let kept = Arc::new(Kept::default());
    let mut pusher = Pusher::new(
        world.config.clone(),
        world.clock.clone(),
        world.shared.push.clone(),
        kept.clone(),
        &world.store,
    )
    .unwrap();
    // A test is a write: it must be sent as JSON, and a refused one queues
    // nothing.
    let (code, _) = call(
        &world,
        &phone.session,
        "POST",
        "/api/push/test",
        "Content-Type: text/plain\r\n",
        "{}",
    );
    assert_eq!(code, "415");
    let (code, _) = call(&world, &phone.session, "POST", "/api/push/test", "", "");
    assert_eq!(code, "415");
    pusher.tick(&world.store).unwrap();
    assert!(kept.0.lock().unwrap().is_empty());
    assert_eq!(
        write(&world, &phone.session, "/api/push/test", &json!({})).0,
        "200"
    );
    pusher.tick(&world.store).unwrap();
    assert_eq!(*kept.0.lock().unwrap(), [ENDPOINT]);

    let now = || world.clock.monotonic();
    let visible = format!("X-Yard-Visible: {id}\r\n");
    let answer = send(
        world.addr,
        format!(
            "GET /api/system HTTP/1.1\r\nHost: {}\r\n{visible}\r\n",
            world.addr
        )
        .as_bytes(),
    );
    assert_eq!(status(&answer), "401", "{answer}");
    assert!(!world.shared.push.in_view(id, now()), "not signed in");
    let (code, _) = call(&world, &phone.session, "GET", "/api/system", &visible, "");
    assert_eq!(code, "200");
    assert!(world.shared.push.in_view(id, now()));
    assert!(!world.shared.push.in_view(id + 1, now()));
}

/// While a device's sends fail, System shows a push trouble line.
#[test]
fn a_failing_device_raises_the_trouble_line() {
    let (world, phone) = console("push-trouble", true);
    let id = web_device(&world, 1);
    let push_lines = |system: &Value| -> Vec<Value> {
        system["trouble"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|line| line["kind"] == "push")
            .cloned()
            .collect()
    };
    assert!(push_lines(&read(&world, &phone.session, "/api/system")).is_empty());
    world.store.push_failed(id, Some(500)).unwrap();
    let lines = push_lines(&read(&world, &phone.session, "/api/system"));
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["count"], 1);
    assert_eq!(lines[0]["since"], world.clock.now().0);
    assert_eq!(
        read(&world, &phone.session, "/api/push")["devices"][0]["failing"],
        true
    );
}

/// The push key's private half is in no read the console gives.
#[test]
fn the_private_key_is_in_no_read() {
    let (world, phone) = console("push-private", true);
    let (code, reply) = call(&world, &phone.session, "GET", "/api/push", "", "");
    assert_eq!(code, "200");
    let private = std::fs::read(crate::push::key_path(&world.config)).unwrap();
    let system = call(&world, &phone.session, "GET", "/api/system", "", "").1;
    for shown in [
        URL_SAFE_NO_PAD.encode(&private),
        base64::engine::general_purpose::STANDARD.encode(&private),
        private
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>(),
    ] {
        assert!(!reply.contains(&shown));
        assert!(!system.contains(&shown));
    }
}

/// A transport that tells the test it was entered, then never answers until
/// the test ends.
struct Silent {
    entered: Mutex<mpsc::Sender<()>>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl Transport for Silent {
    fn send(&self, _: ureq::http::Request<Vec<u8>>) -> Result<Sent, String> {
        let _ = self.entered.lock().unwrap().send(());
        let _ = self.release.lock().unwrap().recv();
        Err("no answer".to_string())
    }
}

/// A sender stuck on a push service that never answers holds up no post
/// and no read.
#[test]
fn a_push_service_that_never_answers_holds_up_no_post_and_no_read() {
    let (world, phone) = console("push-silent", true);
    web_device(&world, 1);
    let (release, wait) = mpsc::channel();
    let (entered, is_stuck) = mpsc::channel();
    let hub: Arc<Hub> = world.shared.push.clone();
    let store = Store::open(&world.config.database, world.clock.clone()).unwrap();
    let mut pusher = Pusher::new(
        world.config.clone(),
        world.clock.clone(),
        hub,
        Arc::new(Silent {
            entered: Mutex::new(entered),
            release: Mutex::new(wait),
        }),
        &store,
    )
    .unwrap();
    let sender = std::thread::spawn(move || {
        world_question(&store);
        pusher.tick(&store).unwrap();
    });
    // The transport is inside its send, and stays there until `release`
    // is dropped: the sender cannot have finished.
    is_stuck.recv().unwrap();
    assert!(!sender.is_finished());
    let (code, reply) = write(
        &world,
        &phone.session,
        "/api/topics",
        &json!({ "text": "Still there?", "to": "surveyor" }),
    );
    assert_eq!(code, "200", "{reply}");
    read(&world, &phone.session, "/api/system");
    read(&world, &phone.session, "/api/push");
    assert!(!sender.is_finished(), "still waiting on the push service");
    drop(release);
    sender.join().unwrap();
}

/// A question to the owner, which the sender then sends.
fn world_question(store: &Store) {
    store
        .new_post(&crate::store::NewPost {
            sender: "surveyor".to_string(),
            addressee: Some(crate::store::OWNER.to_string()),
            kind: crate::store::PostKind::Question,
            ticket: None,
            reply_to: None,
            body: "Ship it?".to_string(),
        })
        .unwrap();
}

/// A pusher that follows the config in force sends under what a reload put
/// there, not what yardd started with.
#[test]
fn a_pusher_follows_the_config_a_reload_puts_in_force() {
    let (world, _phone) = console("push-reload", true);
    let live = crate::config::Live::loaded(world.config.clone(), toml::Table::new());
    let mut pusher = Pusher::new(
        world.config.clone(),
        world.clock.clone(),
        world.shared.push.clone(),
        Arc::new(Kept::default()),
        &world.store,
    )
    .unwrap()
    .following(live.clone());
    let mut changed = world.config.clone();
    changed.console.as_mut().unwrap().push_contact = Some("mailto:other@example.com".into());
    live.replace(changed, toml::Table::new());
    pusher.tick(&world.store).unwrap();
    assert_eq!(
        pusher
            .config
            .console
            .as_ref()
            .unwrap()
            .push_contact
            .as_deref(),
        Some("mailto:other@example.com")
    );
}

/// The app may send its device key (app.md, Encrypted notifications): a
/// P-256 point in base64 is stored with the subscription, sending again with
/// no key clears it, and a key that is not such a point is refused 400
/// `key` and stores nothing.
#[test]
fn the_app_may_send_a_device_key_and_a_malformed_one_is_refused() {
    use hpke::{Kem as _, Serializable as _};
    let (world, phone) = console("push-app-key", false);
    let token = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let (_, public) = crate::push::apns::Kem::gen_keypair();
    let key = base64::engine::general_purpose::STANDARD.encode(public.to_bytes());
    let compressed = {
        let mut bytes = public.to_bytes().to_vec();
        bytes.truncate(33);
        bytes[0] = 2;
        base64::engine::general_purpose::STANDARD.encode(bytes)
    };
    for bad in [
        "not base64!".to_string(),
        base64::engine::general_purpose::STANDARD.encode([4u8; 65]),
        compressed,
        String::new(),
    ] {
        let app = json!({ "kind": "apns", "token": token, "environment": "sandbox",
                          "label": "iPhone app", "key": bad });
        let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &app);
        assert_eq!(code, "400", "{bad}: {reply}");
        assert_eq!(reply["error"], "key", "{bad}: {reply}");
    }
    assert!(world.store.push_devices().unwrap().is_empty());

    let app = json!({ "kind": "apns", "token": token, "environment": "sandbox",
                      "label": "iPhone app", "key": key });
    let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &app);
    assert_eq!(code, "200", "{reply}");
    let devices = world.store.push_devices().unwrap();
    assert_eq!(devices[0].device_key.as_deref(), Some(key.as_str()));
    let (_, raw) = call(&world, &phone.session, "GET", "/api/push", "", "");
    assert!(!raw.contains(&key), "{raw}");

    let app = json!({ "kind": "apns", "token": token, "environment": "sandbox",
                      "label": "iPhone app" });
    let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &app);
    assert_eq!(code, "200", "{reply}");
    let devices = world.store.push_devices().unwrap();
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].device_key, None);
}

/// The Yard app subscribes by its token and environment, with no contact
/// needed; the read lists it as `apns` and shows neither its token nor, while
/// push to the app is off, anything but the line that names what is unset or
/// why the key file was refused: never the key's path or contents.
#[test]
fn the_app_subscribes_and_the_sheet_says_why_push_to_it_is_off() {
    use std::os::unix::fs::PermissionsExt;
    let (world, phone) = console("push-app", false);
    let token = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
    let app =
        json!({ "kind": "apns", "token": token, "environment": "sandbox", "label": "iPhone app" });
    let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &app);
    assert_eq!(code, "200", "{reply}");
    for bad in [
        json!({ "kind": "apns", "token": "not hex", "environment": "sandbox", "label": "x" }),
        json!({ "kind": "apns", "token": token, "environment": "staging", "label": "x" }),
        json!({ "kind": "apns", "token": token, "environment": "sandbox", "label": "" }),
    ] {
        let (code, reply) = write(&world, &phone.session, "/api/push/subscriptions", &bad);
        assert_eq!(code, "400", "{bad}: {reply}");
    }
    let (code, raw) = call(&world, &phone.session, "GET", "/api/push", "", "");
    assert_eq!(code, "200");
    assert!(!raw.contains(token), "{raw}");
    let push: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(push["devices"][0]["kind"], "apns");
    assert_eq!(push["devices"][0]["label"], "iPhone app");
    assert_eq!(
        push["app_off"],
        "Push to the app is off: set apns_key_file, apns_key_id, apns_team_id, apns_topic in [console]"
    );
    assert_eq!(push["app_key_refused"], false);

    // A key file its group can read is refused, and the sheet says so.
    let path = world.dir.join("AuthKey.p8");
    let secret = "MIGHAgEAMBMGByqGSM49AgEGCCqGSM49AwEHBG0wawIBAQQg";
    std::fs::write(
        &path,
        format!("-----BEGIN PRIVATE KEY-----\n{secret}\n-----END PRIVATE KEY-----\n"),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let mut config = (*world.live.get()).clone();
    let console = config.console.as_mut().unwrap();
    console.apns_key_file = Some(path.clone());
    console.apns_key_id = Some("KEY123".into());
    console.apns_team_id = Some("TEAM456".into());
    console.apns_topic = Some("dev.yard.app".into());
    world.live.replace(config, toml::Table::new());
    let (_, raw) = call(&world, &phone.session, "GET", "/api/push", "", "");
    let push: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        push["app_off"],
        "Push to the app is off: [console] apns_key_file can be read by its group or others: \
         make it readable by yardd alone (chmod 600)"
    );
    assert_eq!(push["app_key_refused"], true);
    for (name, raw) in [
        ("push", raw),
        (
            "system",
            call(&world, &phone.session, "GET", "/api/system", "", "").1,
        ),
        (
            "settings",
            call(&world, &phone.session, "GET", "/api/settings", "", "").1,
        ),
    ] {
        assert!(!raw.contains(&path.display().to_string()), "{name}: {raw}");
        assert!(!raw.contains(secret), "{name}: {raw}");
        assert!(!raw.contains(token), "{name}: {raw}");
    }
    let audit = format!("{:?}", world.store.audit_rows().unwrap());
    assert!(!audit.contains(token), "{audit}");
}
