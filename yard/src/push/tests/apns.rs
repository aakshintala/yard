//! Sends to the Yard app through Apple's push service (app.md,
//! Notifications; D-301-1), against the fake push service: what each
//! notification carries, the host the device's environment picks, the key
//! file's mode, the token's renewal, and the settings that turn it off. What
//! is sealed of a post's message is in `text.rs`.

use std::os::unix::fs::PermissionsExt;

use base64::engine::general_purpose::STANDARD;
use ring::signature::{ECDSA_P256_SHA256_FIXED, EcdsaKeyPair, KeyPair as _, UnparsedPublicKey};

use super::*;
use crate::push::apns::{self, Settings, TOKEN_RENEW};

pub(super) const TOKEN: &str = "a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f90";
const SANDBOX_TOKEN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

/// An Apple push key, as the `.p8` file holds it, and its public half.
pub(super) fn p8() -> (String, Vec<u8>) {
    let rng = ring::rand::SystemRandom::new();
    let der = EcdsaKeyPair::generate_pkcs8(&ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
        .unwrap();
    let pair = EcdsaKeyPair::from_pkcs8(
        &ring::signature::ECDSA_P256_SHA256_FIXED_SIGNING,
        der.as_ref(),
        &rng,
    )
    .unwrap();
    let body = base64::engine::general_purpose::STANDARD.encode(der.as_ref());
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect();
    let pem = format!(
        "-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n",
        lines.join("\n")
    );
    (pem, pair.public_key().as_ref().to_vec())
}

/// Write `pem` to `AuthKey.p8` in `dir` with `mode`.
pub(super) fn key_file(dir: &Path, pem: &str, mode: u32) -> PathBuf {
    let path = dir.join("AuthKey.p8");
    std::fs::write(&path, pem).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    path
}

pub(super) const SETTINGS: &str =
    "apns_key_id = \"KEY123\"\napns_team_id = \"TEAM456\"\napns_topic = \"dev.yard.app\"\n";

/// A bench whose four settings are set and whose key file is `mode`.
pub(super) fn app_bench(name: &str, mode: u32) -> (Bench, String, Vec<u8>) {
    let (pem, public) = p8();
    let held = pem.clone();
    let bench = bench_with(name, move |dir| {
        let path = key_file(dir, &held, mode);
        format!(
            "apns_key_file = {:?}\n{SETTINGS}",
            path.display().to_string()
        )
    });
    (bench, pem, public)
}

impl Bench {
    fn app(&self, token: &str, environment: &str) -> i64 {
        self.keyed_app(token, environment, None)
    }

    pub(super) fn keyed_app(&self, token: &str, environment: &str, key: Option<&str>) -> i64 {
        self.store
            .add_apns_device(token, environment, key, "Phone app", &self.bound(), OWNER)
            .unwrap()
    }
}

/// A device key pair, as the app would make it: the private half and the
/// public half as the app sends it, raw X9.63 in base64.
pub(super) fn device_key() -> (<apns::Kem as hpke::Kem>::PrivateKey, String) {
    use hpke::{Kem as _, Serializable as _};
    let (private, public) = apns::Kem::gen_keypair();
    (private, STANDARD.encode(public.to_bytes()))
}

/// `ct` and `enc` of `sent` opened with `private`, as the app's extension
/// will.
pub(super) fn open(sent: &Value, private: &<apns::Kem as hpke::Kem>::PrivateKey) -> Value {
    use hpke::Deserializable as _;
    let enc = STANDARD.decode(sent["enc"].as_str().unwrap()).unwrap();
    let ct = STANDARD.decode(sent["ct"].as_str().unwrap()).unwrap();
    let enc = <apns::Kem as hpke::Kem>::EncappedKey::from_bytes(&enc).unwrap();
    let plain = hpke::single_shot_open::<apns::Aead, apns::Kdf, apns::Kem>(
        &hpke::OpModeR::Base,
        private,
        &enc,
        apns::HPKE_INFO,
        &ct,
        b"",
    )
    .expect("the payload opens with the device's private key");
    serde_json::from_slice(&plain).unwrap()
}

/// Whether `sent` is the role-only payload: no ciphertext, no
/// `mutable-content` and no category.
fn role_only(sent: &Value) -> bool {
    sent.get("ct").is_none()
        && sent.get("enc").is_none()
        && sent["aps"].get("mutable-content").is_none()
        && sent["aps"].get("category").is_none()
}

/// The words `sent` carries in the clear: its alert's title and body,
/// never searching the opaque `ct` and `enc`.
fn clear_text(sent: &Value) -> String {
    let alert = &sent["aps"]["alert"];
    format!(
        "{} {}",
        alert["title"].as_str().unwrap(),
        alert["body"].as_str().unwrap()
    )
}

/// A device that registered a key is sent the thread's title and id
/// encrypted to it, which its private key opens, with `mutable-content`;
/// the visible alert stays the role-only line and the title is nowhere in
/// the clear. No notification names a category (D-311-1).
#[test]
fn a_keyed_device_is_sent_the_title_and_card_id_encrypted_to_its_key() {
    let (mut bench, _, _) = app_bench("apns-keyed", 0o600);
    let (private, key) = device_key();
    let id = bench.keyed_app(TOKEN, "production", Some(&key));
    let root = bench.post(
        "surveyor",
        OWNER,
        PostKind::Question,
        None,
        "Ship the docs today?",
    );
    let got = bench.tick();
    let sent = payload(&got[0]);
    assert_eq!(
        sent["aps"]["alert"],
        json!({ "title": "surveyor", "body": "needs you" })
    );
    assert_eq!(sent["aps"]["mutable-content"], 1);
    assert!(sent["aps"].get("category").is_none(), "{sent}");
    assert_eq!(sent["thread"], json!(root.to_string()));
    // In the clear: the app reads it without the extension.
    assert_eq!(sent["device"], json!(id.to_string()));
    assert_eq!(clear_text(&sent), "surveyor needs you");
    // The message is the title again, so no subtitle is sealed.
    assert_eq!(
        open(&sent, &private),
        json!({
            "title": "Ship the docs today?",
            "card_id": root.to_string(),
            "origin": null,
            "text": "Ship the docs today?",
        })
    );

    // The test has no thread: a null card id, no category.
    bench.hub.ask_test();
    let got = bench.tick();
    let sent = payload(&got[0]);
    assert!(sent["aps"].get("category").is_none(), "{sent}");
    assert_eq!(
        open(&sent, &private),
        json!({ "title": "Test notification", "card_id": null, "origin": null })
    );

    // A record to confirm: the question asked is sealed, and the record's
    // name rides in the clear so a press opens its card.
    let ticket = crate::store::testing::ticket(&bench.store, "one", &[]).id;
    let record = record_on(&bench, ticket);
    let got = bench.tick();
    let sent = payload(&got[0]);
    assert_eq!(clear_text(&sent), "surveyor needs you");
    assert_eq!(sent["confirm"], record.name());
    assert_eq!(
        open(&sent, &private),
        json!({
            "title": "Needs you to confirm an answer: May I rotate the key?",
            "card_id": null,
            "origin": null,
            "text": "May I rotate the key?",
        })
    );
}

/// With `[console] origin` set, the sealed text names it as a browser writes it (D-1124-2).
#[test]
fn a_keyed_device_is_sent_the_consoles_origin_sealed_with_the_card() {
    let (pem, _) = p8();
    let mut bench = bench_with("apns-origin", move |dir| {
        let path = key_file(dir, &pem, 0o600);
        format!(
            "apns_key_file = {:?}\n{SETTINGS}origin = \"https://Box.Example.ts.net:443\"\n",
            path.display().to_string()
        )
    });
    let (private, key) = device_key();
    bench.keyed_app(TOKEN, "production", Some(&key));
    let card = bench.post("flywheel", OWNER, PostKind::Question, None, "Ship it?");
    let got = bench.tick();
    let sealed = open(&payload(&got[0]), &private);
    assert_eq!(sealed["origin"], "https://box.example.ts.net");
    assert_eq!(sealed["card_id"], card.to_string());
}

/// A device with no key, and one whose stored key cannot be sealed to, get
/// today's role-only payload.
#[test]
fn an_unkeyed_device_or_a_failed_encryption_gets_the_role_only_payload() {
    let (mut bench, _, _) = app_bench("apns-unkeyed", 0o600);
    let unkeyed = bench.app(TOKEN, "production");
    // A stored key that is not a P-256 point, as an older or damaged row
    // could hold: sealing fails.
    let damaged = bench.keyed_app(SANDBOX_TOKEN, "sandbox", Some("AAAA"));
    let card = bench.post("flywheel", OWNER, PostKind::Question, None, "Ship it?");
    let got = bench.tick();
    assert_eq!(got.len(), 2);
    for got in &got {
        let sent = payload(got);
        assert!(role_only(&sent), "{sent}");
        assert_eq!(
            sent["aps"]["alert"],
            json!({ "title": "flywheel", "body": "needs you" })
        );
        assert_eq!(sent["thread"], json!(card.to_string()));
        // Each is told its own registration.
        let id = match got.endpoint.ends_with(SANDBOX_TOKEN) {
            true => damaged,
            false => unkeyed,
        };
        assert_eq!(sent["device"], json!(id.to_string()));
    }
}

pub(super) fn payload(got: &Got) -> Value {
    serde_json::from_slice(&got.body).unwrap()
}

/// The token's header and claims, after checking its signature with
/// `public`.
fn token_of(got: &Got, public: &[u8]) -> (Value, Value) {
    let bearer = got.headers["authorization"].to_str().unwrap();
    let token = bearer.strip_prefix("bearer ").unwrap();
    let parts: Vec<&str> = token.split('.').collect();
    let [header, claims, signature] = parts[..] else {
        panic!("{token}")
    };
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, public)
        .verify(
            format!("{header}.{claims}").as_bytes(),
            &URL_SAFE_NO_PAD.decode(signature).unwrap(),
        )
        .expect("the token is signed with the key file's key");
    let decode = |part: &str| -> Value {
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(part).unwrap()).unwrap()
    };
    (decode(header), decode(claims))
}

/// Every rule's notification reaches the app as the role's name and one of
/// two fixed lines, with the thread's id, the device's registration id and
/// the Needs you count as the badge, and nothing else: never the title, the post's text, the command
/// or an alert's headline. The host is the one the device registered for.
#[test]
fn the_app_is_sent_the_role_a_fixed_line_the_thread_and_the_badge_and_nothing_else() {
    let (mut bench, _, public) = app_bench("apns-words", 0o600);
    let id = bench.app(TOKEN, "production");
    let root = bench.post(
        "surveyor",
        OWNER,
        PostKind::Question,
        None,
        "Ship the docs today?\nThe text below is private.",
    );
    let got = bench.tick();
    assert_eq!(got.len(), 1);
    let got = &got[0];
    assert_eq!(
        got.endpoint,
        format!("https://api.push.apple.com/3/device/{TOKEN}")
    );
    assert_eq!(
        payload(got),
        json!({
            "aps": { "alert": { "title": "surveyor", "body": "needs you" }, "badge": 1 },
            "thread": root.to_string(),
            "device": id.to_string(),
        })
    );
    let body = String::from_utf8_lossy(&got.body);
    assert!(
        !body.contains("Ship") && !body.contains("private"),
        "{body}"
    );
    assert_eq!(got.headers["apns-topic"], "dev.yard.app");
    assert_eq!(got.headers["apns-push-type"], "alert");
    assert_eq!(got.headers["apns-collapse-id"], format!("thread-{root}"));
    let expires = bench.clock.now().0 / 1000 + 14_400;
    assert_eq!(got.headers["apns-expiration"], expires.to_string());
    let (header, claims) = token_of(got, &public);
    assert_eq!(header, json!({ "alg": "ES256", "kid": "KEY123" }));
    assert_eq!(
        claims,
        json!({ "iss": "TEAM456", "iat": bench.clock.now().0 / 1000 })
    );

    // An alert to all is in no thread: "needs you", no headline, no thread.
    bench.pass(ONE_PER_THREAD);
    bench.post(
        "switchyard",
        "all",
        PostKind::Alert,
        None,
        "The box is down",
    );
    let got = bench.tick();
    let sent = payload(&got[0]);
    assert_eq!(
        sent["aps"]["alert"],
        json!({ "title": "switchyard", "body": "needs you" })
    );
    assert!(sent.get("thread").is_none(), "{sent}");
    assert!(got[0].headers.get("apns-collapse-id").is_none());
    assert!(!sent.to_string().contains("box"));

    // A record to confirm that names no thread: its name, and no words.
    let ticket = crate::store::testing::ticket(&bench.store, "one", &[]).id;
    let record = record_on(&bench, ticket);
    let got = bench.tick();
    let sent = payload(&got[0]);
    assert_eq!(
        sent["aps"]["alert"],
        json!({ "title": "surveyor", "body": "needs you" })
    );
    assert!(sent.get("thread").is_none(), "{sent}");
    assert_eq!(sent["confirm"], record.name());
    assert!(
        !sent.to_string().contains("rotate") && !sent.to_string().contains(&ticket.to_string())
    );
    assert_eq!(
        sent["aps"]["badge"],
        crate::service::console::topics::needs_you_count(&bench.store).unwrap()
    );

    // The test: its own fixed words, no thread.
    bench.hub.ask_test();
    let got = bench.tick();
    assert_eq!(
        payload(&got[0]),
        json!({ "aps": { "alert": { "title": "yard", "body": "Test notification" },
                         "badge": crate::service::console::topics::needs_you_count(&bench.store).unwrap() },
                "device": id.to_string() })
    );
}

/// Two questions asked in one thread each notify, at once, and each names
/// its own question beside the thread, so neither replaces the other.
#[test]
fn each_question_in_a_thread_has_its_own_notification() {
    let (mut bench, _, _) = app_bench("apns-inside", 0o600);
    bench.app(TOKEN, "production");
    let root = bench.post(
        "surveyor",
        "surveyor",
        PostKind::Post,
        None,
        "The docs plan.",
    );
    let ask = |text| bench.post("surveyor", OWNER, PostKind::Question, Some(root), text);
    let asked = [ask("Ship the docs?"), ask("Drop the old guide?")];
    let got = bench.tick();
    let named: Vec<Value> = got
        .iter()
        .map(|got| payload(got)["question"].clone())
        .collect();
    assert_eq!(named, asked.map(|id| json!(id.to_string())));
    for got in &got {
        assert_eq!(payload(got)["thread"], json!(root.to_string()));
    }
}

/// A device registered at development signing is sent through Apple's
/// sandbox host; a host not in `push_hosts` is not called.
#[test]
fn the_environment_picks_the_host() {
    let (mut bench, _, _) = app_bench("apns-sandbox", 0o600);
    let id = bench.app(SANDBOX_TOKEN, "sandbox");
    bench.hub.ask_test();
    let got = bench.tick();
    assert_eq!(
        got[0].endpoint,
        format!("https://api.sandbox.push.apple.com/3/device/{SANDBOX_TOKEN}")
    );
    if let Some(console) = bench.pusher.config.console.as_mut() {
        console.push_hosts = vec!["fcm.googleapis.com".to_string()];
    }
    bench.hub.ask_test();
    assert!(bench.tick().is_empty());
    assert!(
        bench
            .store
            .push_device(id)
            .unwrap()
            .unwrap()
            .failing_since
            .is_some()
    );
}

/// The token is kept for the first 20 minutes and renewed before the hour:
/// the same at 39 minutes, a new one at 41.
#[test]
fn a_token_is_renewed_inside_20_to_60_minutes() {
    let (mut bench, _, public) = app_bench("apns-renew", 0o600);
    bench.app(TOKEN, "production");
    let bearer = |bench: &mut Bench| {
        bench.hub.ask_test();
        let got = bench.tick();
        let (_, claims) = token_of(&got[0], &public);
        (
            got[0].headers["authorization"].clone(),
            claims["iat"].clone(),
        )
    };
    let (first, made) = bearer(&mut bench);
    assert!(
        TOKEN_RENEW >= Duration::from_secs(20 * 60) && TOKEN_RENEW <= Duration::from_secs(60 * 60)
    );
    bench.pass(Duration::from_secs(20 * 60));
    assert_eq!(bearer(&mut bench).0, first, "kept at 20 minutes");
    bench.pass(Duration::from_secs(19 * 60));
    assert_eq!(bearer(&mut bench).0, first, "kept at 39 minutes");
    bench.pass(Duration::from_secs(2 * 60));
    let (renewed, at) = bearer(&mut bench);
    assert_ne!(renewed, first, "renewed by 41 minutes");
    assert_eq!(at.as_i64().unwrap() - made.as_i64().unwrap(), 41 * 60);
}

/// A key file its group or others can read is not loaded: nothing goes to
/// the app, and the line says why without its path or contents. The web
/// devices are still sent to.
#[test]
fn a_key_file_readable_by_group_or_others_is_not_loaded() {
    for mode in [0o640, 0o604, 0o644] {
        let (mut bench, pem, _) = app_bench(&format!("apns-mode-{mode:o}"), mode);
        bench.app(TOKEN, "production");
        let web = bench.device(1);
        bench.hub.ask_test();
        let got = bench.tick();
        assert_eq!(got.len(), 1, "{mode:o}: only the browser");
        assert_eq!(got[0].endpoint, web.endpoint);
        let line = Settings::load(&bench.config).unwrap_err();
        assert_eq!(
            line,
            "Push to the app is off: [console] apns_key_file can be read by its group or \
             others: make it readable by yardd alone (chmod 600)"
        );
        assert_eq!(apns::off(&bench.config), Some((line.clone(), true)));
        let path = bench
            .config
            .console
            .as_ref()
            .unwrap()
            .apns_key_file
            .clone()
            .unwrap();
        assert!(!line.contains(&path.display().to_string()));
        assert!(!line.contains(pem.lines().nth(1).unwrap()));
    }
}

/// While any of the four settings is unset nothing goes to the app, and the
/// line names each one unset. The key is in no event, and neither the key
/// nor its settings show in `Debug`.
#[test]
fn nothing_is_sent_while_a_setting_is_unset_and_the_key_is_in_no_event() {
    let mut bench = bench("apns-unset");
    bench.app(TOKEN, "production");
    bench.hub.ask_test();
    assert!(bench.tick().is_empty());
    assert_eq!(
        apns::off(&bench.config),
        Some((
            "Push to the app is off: set apns_key_file, apns_key_id, apns_team_id, apns_topic \
             in [console]"
                .to_string(),
            false
        ))
    );
    let (pem, _) = p8();
    let file = key_file(&bench._dir, &pem, 0o600);
    let console = bench.pusher.config.console.as_mut().unwrap();
    console.apns_key_file = Some(file.clone());
    console.apns_team_id = Some("TEAM456".into());
    let line = Settings::load(&bench.pusher.config).unwrap_err();
    assert_eq!(
        line,
        "Push to the app is off: set apns_key_id, apns_topic in [console]"
    );
    bench.hub.ask_test();
    assert!(bench.tick().is_empty());
    let console = bench.pusher.config.console.as_mut().unwrap();
    console.apns_key_id = Some("KEY123".into());
    console.apns_topic = Some("dev.yard.app".into());
    let settings = Settings::load(&bench.pusher.config).unwrap();
    let shown = format!("{settings:?}");
    assert!(!shown.contains(pem.lines().nth(1).unwrap()), "{shown}");
    bench.hub.ask_test();
    let got = bench.tick();
    assert_eq!(got.len(), 1, "sent once every setting is set");
    let bearer = got[0].headers["authorization"]
        .to_str()
        .unwrap()
        .to_string();
    let jwt = bearer.strip_prefix("bearer ").unwrap();
    let audit: String = bench
        .store
        .audit_rows()
        .unwrap()
        .into_iter()
        .map(|(_, action, subject)| format!("{action} {subject}\n"))
        .collect();
    let events: String = bench
        .store
        .events_since(Timestamp(0))
        .unwrap()
        .iter()
        .map(|event| format!("{event:?}\n"))
        .collect();
    for shown in [&audit, &events] {
        assert!(!shown.contains(jwt), "{shown}");
        assert!(!shown.contains(TOKEN), "{shown}");
        assert!(!shown.contains(&file.display().to_string()), "{shown}");
        assert!(!shown.contains(pem.lines().nth(1).unwrap()), "{shown}");
    }
}

/// A token the app hands over is hex; another environment is refused.
#[test]
fn a_device_token_is_hex_and_the_environment_is_known() {
    assert!(apns::check_token(TOKEN).is_ok());
    for bad in ["", "abc", "zz", &"a".repeat(202), "a1b2 c3"] {
        assert!(apns::check_token(bad).is_err(), "{bad:?}");
    }
    assert_eq!(apns::host_for("sandbox"), Some(apns::SANDBOX_HOST));
    assert_eq!(apns::host_for("production"), Some(apns::PRODUCTION_HOST));
    assert_eq!(apns::host_for("staging"), None);
}

/// systemd hands `LoadCredential=` to a `User=` service as a root-owned file
/// whose ACL mask reads as group-readable. `/etc/sudoers` has that owner and
/// mode, so with `/etc` as the credentials directory it stands for one: the
/// mode rule lets it through, and only reading it fails here. A child process
/// carries the variable, so no other test sees it.
#[test]
fn a_root_owned_0440_credential_is_not_refused_for_its_mode() {
    const NAME: &str = "a_root_owned_0440_credential_is_not_refused_for_its_mode";
    // hermetic: this test sets it for the child it starts below.
    if std::env::var_os("CREDENTIALS_DIRECTORY").is_some_and(|dir| dir == "/etc") {
        let line = apns::ApnsKey::open(Path::new("/etc/sudoers")).unwrap_err();
        assert!(!line.contains("group or others"), "{line}");
        return;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    let out = crate::testing::command(std::env::current_exe().unwrap())
        .args(["--exact", &format!("{module}::{NAME}"), "--nocapture"])
        .env("CREDENTIALS_DIRECTORY", "/etc")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

/// A root-owned credential directly in the credentials directory is read in
/// any group-readable mode; the same mode elsewhere, a file another user owns,
/// a file others can read, or one group can write is refused (t-1422).
#[test]
fn a_credential_is_read_by_its_mode_only_in_the_credentials_directory() {
    assert!(
        apns::mode_allows(0o100440, 0, true),
        "0440 root-owned credential"
    );
    assert!(!apns::mode_allows(0o100440, 0, false), "0440 elsewhere");
    assert!(
        !apns::mode_allows(0o100440, 1000, true),
        "0440 not root-owned"
    );
    assert!(!apns::mode_allows(0o100444, 0, true), "others can read it");
    assert!(!apns::mode_allows(0o100460, 0, true), "group can write it");
    assert!(apns::mode_allows(0o100600, 1000, false), "0600 elsewhere");
}

/// A valid key as systemd hands it over loads through the whole of opening it:
/// root-owned, 0440, directly in the credentials directory. The owner is
/// given, since a test cannot make a root-owned file. The same key elsewhere,
/// one others can read or its group can write, and one another user owns are
/// each refused for their mode (t-1422).
#[test]
fn a_valid_0440_credential_loads_and_others_are_refused() {
    use std::os::unix::fs::MetadataExt as _;
    let dir = crate::testing::TempDir::new("apns", "credential");
    let credentials = dir.join("credentials");
    let below = credentials.join("below");
    std::fs::create_dir_all(&below).unwrap();
    let (pem, _) = p8();
    let open = |at: &Path, mode: u32, owner: u32| {
        let path = key_file(at, &pem, mode);
        let got = apns::ApnsKey::open_owned(&path, Some(&credentials), |_| owner);
        std::fs::remove_file(&path).unwrap();
        got.map(|_| ())
    };
    assert_eq!(open(&credentials, 0o440, 0), Ok(()));
    for (why, at, mode, owner) in [
        ("elsewhere", &*dir, 0o440, 0),
        ("in a directory below", &below, 0o440, 0),
        ("others can read it", &credentials, 0o444, 0),
        ("group can write it", &credentials, 0o460, 0),
        ("another user owns it", &credentials, 0o440, 1000),
    ] {
        let line = open(at, mode, owner).unwrap_err();
        assert!(line.contains("group or others"), "{why}: {line}");
    }

    // `open_in` goes by the file's real owner: this test's own user.
    let path = key_file(&credentials, &pem, 0o440);
    let root = std::fs::metadata(&path).unwrap().uid() == 0;
    let got = apns::ApnsKey::open_in(&path, Some(&credentials));
    assert_eq!(got.is_ok(), root, "{got:?}");
}

/// A key file in a directory other than the credentials directory, with group
/// access, is refused by `open_in`: the exception does not reach it.
#[test]
fn a_group_readable_key_outside_the_credentials_directory_is_refused() {
    let dir = crate::testing::temp_path("apns-outside-credentials");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("credentials")).unwrap();
    let path = dir.join("apns.p8");
    std::fs::write(&path, p8().0).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o440)).unwrap();
    let line = apns::ApnsKey::open_in(&path, Some(&dir.join("credentials"))).unwrap_err();
    assert!(line.contains("group or others"), "{line}");
    let _ = std::fs::remove_dir_all(&dir);
}
