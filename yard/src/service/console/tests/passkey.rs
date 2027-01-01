//! The owner's passkey through a socket: enrolment with a code, sign-in to a
//! session, and the two tiers of writes, against [`TEST_WRITE`], a signed
//! write route only the tests have, and the topic writes. The authenticator
//! is a throwaway P-256 key made per test; the topic write tests enrol, sign
//! in and sign with it too.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

use super::*;
use crate::service::owner::code_hash;

const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;
const BACKUP_ELIGIBLE: u8 = 0x08;
const BACKUP_STATE: u8 = 0x10;
const ATTESTED: u8 = 0x40;

/// A passkey in software: what a phone's authenticator does, with no
/// attestation. `counter` is the signature counter it reports next.
pub(super) struct Authenticator {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    id: Vec<u8>,
    counter: u32,
    flags: u8,
    /// The session cookie this device signed in with.
    pub(super) session: String,
}

impl Authenticator {
    pub(super) fn new(id: u8) -> Authenticator {
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        Authenticator {
            key: EcdsaKeyPair::from_pkcs8(alg, pkcs8.as_ref(), &rng).unwrap(),
            rng,
            id: vec![id; 16],
            counter: 0,
            flags: USER_PRESENT | USER_VERIFIED,
            session: String::new(),
        }
    }

    fn client_data(kind: &str, options: &Value, origin: &str) -> Vec<u8> {
        let challenge = options["publicKey"]["challenge"].as_str().unwrap();
        json!({"type": kind, "challenge": challenge, "origin": origin, "crossOrigin": false})
            .to_string()
            .into_bytes()
    }

    /// The authenticator data: the relying party's hash, the flags and the
    /// counter, then for a new credential its id and COSE public key.
    fn data(&self, options: &Value, attested: bool) -> Vec<u8> {
        let rp = match attested {
            true => options["publicKey"]["rp"]["id"].as_str().unwrap(),
            false => options["publicKey"]["rpId"].as_str().unwrap(),
        };
        let mut data = digest(&SHA256, rp.as_bytes()).as_ref().to_vec();
        data.push(self.flags | if attested { ATTESTED } else { 0 });
        data.extend_from_slice(&self.counter.to_be_bytes());
        if attested {
            let point = self.key.public_key().as_ref();
            data.extend_from_slice(&[0; 16]);
            data.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
            data.extend_from_slice(&self.id);
            // CBOR: {1: 2, 3: -7, -1: 1, -2: x, -3: y}, an ES256 key.
            data.extend_from_slice(&[0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20]);
            data.extend_from_slice(&point[1..33]);
            data.extend_from_slice(&[0x22, 0x58, 0x20]);
            data.extend_from_slice(&point[33..65]);
        }
        data
    }

    /// What `navigator.credentials.create(...).toJSON()` gives.
    fn create(&self, options: &Value, origin: &str) -> Value {
        let data = self.data(options, true);
        // CBOR: {"fmt": "none", "attStmt": {}, "authData": <bytes>}.
        let mut object = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
        object.push(u8::try_from(data.len()).unwrap());
        object.extend_from_slice(&data);
        let id = URL_SAFE_NO_PAD.encode(&self.id);
        json!({
            "id": id,
            "rawId": id,
            "type": "public-key",
            "authenticatorAttachment": "platform",
            "clientExtensionResults": {"credProps": {"rk": true}},
            "response": {
                "clientDataJSON": URL_SAFE_NO_PAD.encode(Self::client_data("webauthn.create", options, origin)),
                "attestationObject": URL_SAFE_NO_PAD.encode(object),
                "authenticatorData": URL_SAFE_NO_PAD.encode(&data),
                "publicKeyAlgorithm": -7,
                "transports": ["internal", "hybrid"],
            },
        })
    }

    /// What `navigator.credentials.get(...).toJSON()` gives, as the
    /// `X-Yard-Assertion` header carries it.
    fn get(&self, options: &Value, origin: &str) -> String {
        let data = self.data(options, false);
        let client = Self::client_data("webauthn.get", options, origin);
        let mut signed = data.clone();
        signed.extend_from_slice(digest(&SHA256, &client).as_ref());
        let signature = self.key.sign(&self.rng, &signed).unwrap();
        let id = URL_SAFE_NO_PAD.encode(&self.id);
        let assertion = json!({
            "id": id,
            "rawId": id,
            "type": "public-key",
            "authenticatorAttachment": "platform",
            "clientExtensionResults": {},
            "response": {
                "clientDataJSON": URL_SAFE_NO_PAD.encode(client),
                "authenticatorData": URL_SAFE_NO_PAD.encode(data),
                "signature": URL_SAFE_NO_PAD.encode(signature.as_ref()),
                "userHandle": null,
            },
        });
        STANDARD.encode(assertion.to_string())
    }
}

pub(super) fn origin(addr: SocketAddr) -> String {
    format!("http://localhost:{}", addr.port())
}

/// Send `body` as JSON with `method`, with the session cookie and the
/// assertion header when given.
pub(super) fn request(
    addr: SocketAddr,
    session: Option<&str>,
    method: &str,
    path: &str,
    body: &str,
    assertion: Option<&str>,
) -> String {
    let assertion = assertion.map_or(String::new(), |a| format!("X-Yard-Assertion: {a}\r\n"));
    send_with(addr, session, method, path, body, &assertion)
}

/// Send `body` as JSON with `method`, the session cookie when given, and
/// `extra` header lines, each ending in CRLF.
pub(super) fn send_with(
    addr: SocketAddr,
    session: Option<&str>,
    method: &str,
    path: &str,
    body: &str,
    extra: &str,
) -> String {
    let assertion = extra;
    let cookie = session.map_or(String::new(), |s| {
        format!("Cookie: other=1; yard_session={s}\r\n")
    });
    let text = format!(
        "{method} {path} HTTP/1.1\r\nOrigin: {}\r\nContent-Type: application/json\r\n{assertion}\
         {cookie}Content-Length: {}\r\n\r\n{body}",
        origin(addr),
        body.len()
    );
    send(addr, text.as_bytes())
}

fn post(addr: SocketAddr, path: &str, body: &Value) -> String {
    request(addr, None, "POST", path, &body.to_string(), None)
}

pub(super) fn json_body(answer: &str) -> Value {
    serde_json::from_str(body(answer)).unwrap()
}

/// A code as `yard owner enroll` stores it, good for 10 minutes.
pub(super) fn code(world: &World, code: &str, label: &str) {
    let expires = Timestamp(world.store.now().0 + 600_000);
    world
        .store
        .new_enrolment(&code_hash(code), label, expires, "admin")
        .unwrap();
}

/// Trade `code` for a passkey on `authenticator`; the answer to the last step.
pub(super) fn enrol(addr: SocketAddr, authenticator: &Authenticator, code: &str) -> String {
    let options = post(addr, "/auth/enrol/options", &json!({ "code": code }));
    if status(&options) != "200" {
        return options;
    }
    let credential = authenticator.create(&json_body(&options), &origin(addr));
    let body = json!({"code": code, "credential": credential});
    post(addr, "/auth/enrol", &body)
}

/// A sign-in assertion from `authenticator`, as `/auth/login` takes it.
fn login_assertion(addr: SocketAddr, authenticator: &Authenticator) -> Value {
    let options = post(addr, "/auth/login/options", &json!({}));
    assert_eq!(status(&options), "200", "{options}");
    let assertion = authenticator.get(&json_body(&options), &origin(addr));
    serde_json::from_slice(&STANDARD.decode(assertion).unwrap()).unwrap()
}

/// Sign in with `credential`: the answer, and the session cookie it set.
fn login(addr: SocketAddr, credential: &Value) -> (String, Option<String>) {
    let answer = post(addr, "/auth/login", &json!({ "credential": credential }));
    let session = header(&answer, "set-cookie").and_then(|cookie| {
        let value = cookie.strip_prefix("yard_session=")?.split(';').next()?;
        Some(value.to_string()).filter(|value| !value.is_empty())
    });
    (answer, session)
}

/// Sign `authenticator` in; its session is then its cookie.
pub(super) fn sign_in(addr: SocketAddr, authenticator: &mut Authenticator) {
    let (answer, session) = login(addr, &login_assertion(addr, authenticator));
    assert_eq!(status(&answer), "200", "{answer}");
    authenticator.session = session.unwrap();
}

/// A world whose owner has the passkey `phone` on the returned
/// authenticator, signed in, with `[console] signed_writes` on.
pub(super) fn enrolled(name: &str) -> (World, Authenticator) {
    enrolled_with(name, true)
}

/// As [`enrolled`], with `[console] signed_writes` as given.
pub(super) fn enrolled_with(name: &str, signed_writes: bool) -> (World, Authenticator) {
    enrolled_in(world_with_signed_writes(name, signed_writes))
}

/// `world`, with a passkey enrolled and signed in.
pub(super) fn enrolled_in(world: World) -> (World, Authenticator) {
    let mut phone = Authenticator::new(7);
    code(&world, "abcde-12345", "phone");
    let answer = enrol(world.addr, &phone, "abcde-12345");
    assert_eq!(status(&answer), "200", "{answer}");
    sign_in(world.addr, &mut phone);
    (world, phone)
}

/// Ask for a challenge for one write, in `authenticator`'s session, and sign it.
pub(super) fn sign(
    addr: SocketAddr,
    authenticator: &Authenticator,
    path: &str,
    body: &str,
) -> String {
    let options = ask(addr, &authenticator.session, path, body);
    authenticator.get(&options, &origin(addr))
}

/// The request options of a challenge for one write, issued to `session`.
fn ask(addr: SocketAddr, session: &str, path: &str, body: &str) -> Value {
    let asked = json!({"method": "POST", "path": path, "body": body}).to_string();
    let options = request(addr, Some(session), "POST", "/auth/challenge", &asked, None);
    assert_eq!(status(&options), "200", "{options}");
    json_body(&options)
}

/// A 401 whose code is `code` and whose reason holds `why`.
fn refused_with(answer: &str, code: &str, why: &str) {
    assert_eq!(status(answer), "401", "{answer}");
    let error = json_body(answer);
    assert_eq!(error["ok"], false);
    assert_eq!(error["error"], code, "{error}");
    assert!(error["detail"].as_str().unwrap().contains(why), "{error}");
}

/// A signed write refused for its assertion.
fn refused(answer: &str, why: &str) {
    refused_with(answer, "assertion_required", why);
}

#[test]
fn the_owner_enrols_a_passkey_with_a_code_and_its_public_key_is_stored() {
    let (world, phone) = enrolled("enrol");
    let stored = world.store.owner_credentials().unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].label, "phone");
    assert_eq!(stored[0].credential_id, URL_SAFE_NO_PAD.encode(&phone.id));
    // The stored credential holds the key's public point and nothing private.
    let point = phone.key.public_key().as_ref();
    let passkey: Value = serde_json::from_str(&stored[0].passkey).unwrap();
    let key = &passkey["cred"]["cred"]["key"]["EC_EC2"];
    assert_eq!(key["x"], URL_SAFE_NO_PAD.encode(&point[1..33]), "{passkey}");
    assert_eq!(key["y"], URL_SAFE_NO_PAD.encode(&point[33..65]));

    let page = get(world.addr, "/enrol");
    assert_eq!(status(&page), "200");
    assert_eq!(body(&page), ENROL);
    assert_eq!(body(&get(world.addr, "/enrol.js")), ENROL_JS);
}

/// The passkey prompt names the app as everywhere else: "Yard"
/// (console-cards.md, The name).
#[test]
fn the_passkey_prompt_names_the_relying_party_yard() {
    let world = world_with_signed_writes("rp-name", true);
    code(&world, "named", "phone");
    let options = post(world.addr, "/auth/enrol/options", &json!({"code": "named"}));
    assert_eq!(status(&options), "200", "{options}");
    assert_eq!(json_body(&options)["publicKey"]["rp"]["name"], "Yard");
}

#[test]
fn a_code_enrols_once_and_not_when_wrong_or_expired() {
    let (world, _phone) = enrolled("codes");
    let mac = Authenticator::new(8);
    let dead = |answer: &str| {
        assert_eq!(status(answer), "401", "{answer}");
        let error = json_body(answer)["error"].as_str().unwrap().to_string();
        assert!(error.contains("not valid, or it has expired"), "{error}");
    };
    dead(&enrol(world.addr, &mac, "abcde-12345"));
    dead(&enrol(world.addr, &mac, "never-issued"));

    code(&world, "late", "mac");
    let options = post(world.addr, "/auth/enrol/options", &json!({"code": "late"}));
    assert_eq!(status(&options), "200");
    world.clock.advance(Duration::from_secs(600));
    let made = mac.create(&json_body(&options), &origin(world.addr));
    dead(&post(
        world.addr,
        "/auth/enrol",
        &json!({"code": "late", "credential": made}),
    ));
    dead(&post(
        world.addr,
        "/auth/enrol/options",
        &json!({"code": "late"}),
    ));
    assert_eq!(world.store.owner_credentials().unwrap().len(), 1);

    // A credential made for another origin, or with no user verification,
    // is not stored, and the code stays good for a real one.
    code(&world, "fresh", "mac");
    let options = json_body(&post(
        world.addr,
        "/auth/enrol/options",
        &json!({"code": "fresh"}),
    ));
    let elsewhere = mac.create(&options, "https://evil.example");
    let answer = post(
        world.addr,
        "/auth/enrol",
        &json!({"code": "fresh", "credential": elsewhere}),
    );
    assert_eq!(status(&answer), "400", "{answer}");
    let mut unverified = Authenticator::new(9);
    unverified.flags = USER_PRESENT;
    let made = unverified.create(&options, &origin(world.addr));
    let answer = post(
        world.addr,
        "/auth/enrol",
        &json!({"code": "fresh", "credential": made}),
    );
    assert_eq!(status(&answer), "400", "{answer}");
    assert_eq!(world.store.owner_credentials().unwrap().len(), 1);
    assert_eq!(status(&enrol(world.addr, &mac, "fresh")), "200");
    assert_eq!(world.store.owner_credentials().unwrap().len(), 2);
}

#[test]
fn a_code_used_twice_at_once_enrols_one_credential() {
    let world = world_with_passkeys("race-enrol");
    code(&world, "once", "phone");
    let addr = world.addr;
    let answers: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = [1, 2]
            .map(|id| scope.spawn(move || enrol(addr, &Authenticator::new(id), "once")))
            .into_iter()
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let enrolled = answers.iter().filter(|a| status(a) == "200").count();
    assert_eq!(enrolled, 1, "{answers:?}");
    assert_eq!(world.store.owner_credentials().unwrap().len(), 1);
}

#[test]
fn sign_in_sets_a_strict_cookie_for_session_days_and_stores_only_its_hash() {
    let (world, mut phone) = enrolled("login");
    let credential = login_assertion(world.addr, &phone);
    let (answer, session) = login(world.addr, &credential);
    assert_eq!(status(&answer), "200", "{answer}");
    let cookie = header(&answer, "set-cookie").unwrap();
    for part in [
        "Path=/",
        "Max-Age=604800",
        "HttpOnly",
        "Secure",
        "SameSite=Strict",
    ] {
        assert!(cookie.contains(part), "{cookie}");
    }
    let session = session.unwrap();
    assert_eq!(URL_SAFE_NO_PAD.decode(&session).unwrap().len(), 32);
    let hash = crate::service::owner::sha256_hex(session.as_bytes());
    assert_eq!(world.store.session(&hash).unwrap().unwrap().label, "phone");
    assert!(world.store.session(&session).unwrap().is_none());

    // The sign-in assertion is used up.
    let (replayed, none) = login(world.addr, &credential);
    assert_eq!(status(&replayed), "401", "{replayed}");
    assert!(none.is_none());
    // A sign-in assertion is no write's, and a write's signs no one in.
    phone.counter += 1;
    let write = STANDARD
        .decode(sign(world.addr, &phone, TEST_WRITE, "{}"))
        .unwrap();
    let write: Value = serde_json::from_slice(&write).unwrap();
    let (answer, none) = login(world.addr, &write);
    assert_eq!(status(&answer), "401", "{answer}");
    assert!(none.is_none());
    phone.counter += 1;
    let login = login_assertion(world.addr, &phone);
    let login = STANDARD.encode(login.to_string());
    let s = Some(session.as_str());
    refused(
        &request(world.addr, s, "POST", TEST_WRITE, "{}", Some(&login)),
        "for another request",
    );
}

#[test]
fn logout_ends_the_session_and_clears_the_cookie() {
    let (world, phone) = enrolled("logout");
    let s = Some(phone.session.as_str());
    let reply = r#"{"text": "hi"}"#;
    let answer = request(world.addr, s, "POST", "/auth/logout", "{}", None);
    assert_eq!(status(&answer), "200", "{answer}");
    let cookie = header(&answer, "set-cookie").unwrap();
    assert!(cookie.starts_with("yard_session=;"), "{cookie}");
    assert!(cookie.contains("Max-Age=0"), "{cookie}");
    refused_with(
        &request(world.addr, s, "POST", "/api/topics/1/reply", reply, None),
        "sign_in",
        "sign in",
    );
}

#[test]
fn a_session_past_session_days_is_refused() {
    let (world, phone) = enrolled("session-days");
    let s = Some(phone.session.as_str());
    let body = r#"{"text": "hi"}"#;
    // Within the 7 days the session reaches the write, which finds no post.
    world.clock.advance(Duration::from_secs(7 * 86_400 - 1));
    let answer = request(world.addr, s, "POST", "/api/topics/999/reply", body, None);
    assert_eq!(status(&answer), "404", "{answer}");
    world.clock.advance(Duration::from_secs(1));
    refused_with(
        &request(world.addr, s, "POST", "/api/topics/999/reply", body, None),
        "sign_in",
        "sign in",
    );
}

#[test]
fn a_write_with_no_session_is_refused_with_sign_in() {
    let (world, phone) = enrolled("no-session");
    let assertion = sign(world.addr, &phone, TEST_WRITE, "{}");
    for session in [None, Some("forged"), Some("")] {
        for path in [TEST_WRITE, "/api/topics/1/reply"] {
            refused_with(
                &request(world.addr, session, "POST", path, "{}", Some(&assertion)),
                "sign_in",
                "sign in",
            );
        }
        let asked = json!({"method": "POST", "path": TEST_WRITE, "body": "{}"}).to_string();
        let answer = request(world.addr, session, "POST", "/auth/challenge", &asked, None);
        refused_with(&answer, "sign_in", "sign in");
    }
    // The assertion was not used up by any of those.
    let s = Some(phone.session.as_str());
    let answer = request(world.addr, s, "POST", TEST_WRITE, "{}", Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");
}

#[test]
fn a_signed_write_runs_only_with_an_assertion_over_that_write() {
    let (world, phone) = enrolled("write");
    let s = Some(phone.session.as_str());
    let body = r#"{"text": "héllo"}"#;

    refused(
        &request(world.addr, s, "POST", TEST_WRITE, body, None),
        "needs your passkey",
    );
    refused(
        &request(world.addr, s, "POST", TEST_WRITE, body, Some("not base64!")),
        "could not be read",
    );
    refused(
        &request(
            world.addr,
            s,
            "POST",
            TEST_WRITE,
            body,
            Some(&STANDARD.encode("{}")),
        ),
        "could not be read",
    );

    let assertion = sign(world.addr, &phone, TEST_WRITE, body);
    let answer = request(world.addr, s, "POST", TEST_WRITE, body, Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(
        json_body(&answer),
        json!({"ok": true, "by": "phone", "signed": true})
    );
    let used = world.store.owner_credentials().unwrap().remove(0);
    assert_eq!(used.last_used_at, Some(world.store.now()));

    // Replayed: the challenge was consumed.
    refused(
        &request(world.addr, s, "POST", TEST_WRITE, body, Some(&assertion)),
        "expired or was used",
    );
}

#[test]
fn an_assertion_from_another_session_is_refused() {
    let (world, mut phone) = enrolled("other-session");
    let first = phone.session.clone();
    sign_in(world.addr, &mut phone);
    let assertion = sign(world.addr, &phone, TEST_WRITE, "{}");
    let answer = request(
        world.addr,
        Some(&first),
        "POST",
        TEST_WRITE,
        "{}",
        Some(&assertion),
    );
    refused(&answer, "another session");
    let s = Some(phone.session.as_str());
    let answer = request(world.addr, s, "POST", TEST_WRITE, "{}", Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");
}

#[test]
fn an_assertion_for_another_request_or_an_expired_one_is_refused() {
    let (world, phone) = enrolled("mismatch");
    let s = Some(phone.session.as_str());
    let body = r#"{"option": "A"}"#;
    let other = "is for another request";

    let assertion = sign(world.addr, &phone, TEST_WRITE, body);
    let changed = r#"{"option": "B"}"#;
    refused(
        &request(world.addr, s, "POST", TEST_WRITE, changed, Some(&assertion)),
        other,
    );
    let elsewhere = "/api/actions/pause";
    refused(
        &request(world.addr, s, "POST", elsewhere, body, Some(&assertion)),
        other,
    );
    let query = format!("{TEST_WRITE}?x=1");
    refused(
        &request(world.addr, s, "POST", &query, body, Some(&assertion)),
        other,
    );
    refused(
        &request(world.addr, s, "PUT", TEST_WRITE, body, Some(&assertion)),
        other,
    );
    // None of those used the challenge up.
    let answer = request(world.addr, s, "POST", TEST_WRITE, body, Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");

    let late = sign(world.addr, &phone, TEST_WRITE, body);
    world.clock.advance(CHALLENGE_LIFE);
    refused(
        &request(world.addr, s, "POST", TEST_WRITE, body, Some(&late)),
        "expired or was used",
    );
}

#[test]
fn an_assertion_that_does_not_verify_is_refused() {
    let (world, mut phone) = enrolled("verify");
    let session = phone.session.clone();
    let body = "{}";
    let wrong = "did not verify";
    let ask = || ask(world.addr, &session, TEST_WRITE, body);
    let write = |assertion: &str| {
        request(
            world.addr,
            Some(&session),
            "POST",
            TEST_WRITE,
            body,
            Some(assertion),
        )
    };

    // Another key under the phone's credential id.
    let thief = Authenticator::new(7);
    refused(&write(&thief.get(&ask(), &origin(world.addr))), wrong);
    // The phone, on a page of another origin.
    refused(&write(&phone.get(&ask(), "https://evil.example")), wrong);
    // The phone, with no user verification.
    phone.flags = USER_PRESENT;
    refused(&write(&phone.get(&ask(), &origin(world.addr))), wrong);
    phone.flags = USER_PRESENT | USER_VERIFIED;

    // A counter that does not go up: a copy of the key.
    phone.counter = 5;
    let answer = write(&phone.get(&ask(), &origin(world.addr)));
    assert_eq!(status(&answer), "200", "{answer}");
    refused(&write(&phone.get(&ask(), &origin(world.addr))), wrong);
    phone.counter = 6;
    assert_eq!(
        status(&write(&phone.get(&ask(), &origin(world.addr)))),
        "200"
    );
}

#[test]
fn assertions_over_challenges_issued_together_are_not_accepted_out_of_counter_order() {
    let (world, mut phone) = enrolled("counter-order");
    let session = phone.session.clone();
    // Both challenges are issued while the stored counter is 0.
    let ask = || ask(world.addr, &session, TEST_WRITE, "{}");
    let (first, second) = (ask(), ask());
    let write = |assertion: &str| {
        request(
            world.addr,
            Some(&session),
            "POST",
            TEST_WRITE,
            "{}",
            Some(assertion),
        )
    };
    phone.counter = 6;
    let answer = write(&phone.get(&first, &origin(world.addr)));
    assert_eq!(status(&answer), "200", "{answer}");
    // A copy of the key, behind the phone's counter.
    phone.counter = 5;
    let stale = phone.get(&second, &origin(world.addr));
    refused(&write(&stale), "did not verify");
    let stored = world.store.owner_credentials().unwrap().remove(0);
    assert_eq!(stored.sign_count, 6);
    let passkey: Value = serde_json::from_str(&stored.passkey).unwrap();
    assert_eq!(passkey["cred"]["counter"], 6);
    // The refusal left the challenge for the real phone.
    phone.counter = 7;
    let answer = write(&phone.get(&second, &origin(world.addr)));
    assert_eq!(status(&answer), "200", "{answer}");
}

#[test]
fn concurrent_assertions_never_leave_the_stored_counter_behind_an_accepted_one() {
    let (world, mut phone) = enrolled("counter-race");
    let session = phone.session.clone();
    let assertions: Vec<String> = (1..=6)
        .map(|counter| {
            phone.counter = counter;
            let options = ask(world.addr, &session, TEST_WRITE, "{}");
            phone.get(&options, &origin(world.addr))
        })
        .collect();
    let (addr, s) = (world.addr, Some(session.as_str()));
    let answers: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = assertions
            .iter()
            .map(|a| scope.spawn(move || request(addr, s, "POST", TEST_WRITE, "{}", Some(a))))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    // The highest counter passes whenever it arrives, and it is what stays.
    assert_eq!(status(&answers[5]), "200", "{answers:?}");
    let stored = world.store.owner_credentials().unwrap().remove(0);
    assert_eq!(stored.sign_count, 6);
    let passkey: Value = serde_json::from_str(&stored.passkey).unwrap();
    assert_eq!(passkey["cred"]["counter"], 6);
}

#[test]
fn two_assertions_checked_against_one_stored_passkey_each_update_the_newest() {
    // A synced passkey that keeps no counter: every assertion carries 0.
    let world = world_with_signed_writes("stale-passkey", true);
    let mut phone = Authenticator::new(7);
    phone.flags |= BACKUP_ELIGIBLE;
    code(&world, "abcde-12345", "phone");
    let answer = enrol(world.addr, &phone, "abcde-12345");
    assert_eq!(status(&answer), "200", "{answer}");
    sign_in(world.addr, &mut phone);
    let console = console(&world);
    // Both assertions are checked while the stored passkey is backed up
    // nowhere, before either consumes its challenge.
    phone.flags |= BACKUP_STATE;
    let (first, second) = (
        sign(world.addr, &phone, TEST_WRITE, "{}"),
        sign(world.addr, &phone, TEST_WRITE, "{}"),
    );
    let admit = |assertion: &str| {
        console
            .admit(&super::super::Request {
                method: "POST",
                path: TEST_WRITE,
                target: TEST_WRITE,
                content_type: Some("application/json"),
                assertion: Some(assertion),
                challenge: None,
                session: Some(&phone.session),
                fetch: (None, None),
                file_name: None,
                visible: None,
                bearer: false,
                host: None,
                body: b"{}",
            })
            .unwrap()
    };
    let (first, second) = (admit(&first), admit(&second));
    let stored = || -> Value {
        let credential = world.store.owner_credentials().unwrap().remove(0);
        serde_json::from_str(&credential.passkey).unwrap()
    };
    let run = |admitted: &super::super::passkey::Admitted| {
        admitted
            .run(&world.store, || Ok((json!({}), None)))
            .unwrap();
    };
    run(&first);
    assert_eq!(stored()["cred"]["backup_state"], true);
    // The stored passkey moves on past what both assertions were checked
    // against, in a part no assertion carries: here, its transports.
    let mut newer = stored();
    newer["cred"]["transports"] = json!(["usb"]);
    rusqlite::Connection::open(&world.config.database)
        .unwrap()
        .execute(
            "UPDATE owner_credentials SET passkey = ?1",
            [newer.to_string()],
        )
        .unwrap();
    run(&second);
    // The second write updated the passkey as stored when it ran, not the
    // snapshot it was checked against.
    let now = stored();
    assert_eq!(now["cred"]["transports"], json!(["usb"]), "{now}");
    assert_eq!(now["cred"]["backup_state"], true, "{now}");
    assert_eq!(now["cred"]["counter"], 0, "{now}");
}

#[test]
fn two_submissions_of_one_assertion_at_once_run_the_write_once() {
    let (world, phone) = enrolled("race-write");
    let assertion = sign(world.addr, &phone, TEST_WRITE, "{}");
    let (addr, assertion) = (world.addr, assertion.as_str());
    let s = Some(phone.session.as_str());
    let answers: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(move || request(addr, s, "POST", TEST_WRITE, "{}", Some(assertion)))
            })
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let ran = answers.iter().filter(|a| status(a) == "200").count();
    assert_eq!(ran, 1, "{answers:?}");
    for answer in answers.iter().filter(|a| status(a) != "200") {
        refused(answer, "expired or was used");
    }
}

#[test]
fn a_revoked_passkey_signs_nothing_and_its_sessions_end() {
    let (world, phone) = enrolled("revoke");
    let mut mac = Authenticator::new(8);
    code(&world, "mac-code", "mac");
    assert_eq!(status(&enrol(world.addr, &mac, "mac-code")), "200");
    sign_in(world.addr, &mut mac);
    // The phone signs over a challenge issued to the mac's session.
    let options = ask(world.addr, &mac.session, TEST_WRITE, "{}");
    let assertion = phone.get(&options, &origin(world.addr));
    let id = world.store.owner_credentials().unwrap()[0].id;
    assert!(world.store.revoke_owner_credential(id, "admin").unwrap());
    let s = Some(mac.session.as_str());
    refused(
        &request(world.addr, s, "POST", TEST_WRITE, "{}", Some(&assertion)),
        "revoked",
    );
    // The phone's own session ended with it.
    let p = Some(phone.session.as_str());
    let reply = r#"{"text": "hi"}"#;
    refused_with(
        &request(world.addr, p, "POST", "/api/topics/1/reply", reply, None),
        "sign_in",
        "sign in",
    );
    // With no passkey left, sign-in has nothing to ask for.
    let id = world.store.owner_credentials().unwrap()[0].id;
    assert!(world.store.revoke_owner_credential(id, "admin").unwrap());
    let answer = post(world.addr, "/auth/login/options", &json!({}));
    assert_eq!(status(&answer), "409", "{answer}");
}

/// `GET /api/status` is the `yard status` payload, `parks` included, and
/// only a signed-in session reads it.
#[test]
fn the_status_read_needs_a_session() {
    let (world, phone) = enrolled("status-read");
    refused_with(&get(world.addr, "/api/status"), "sign_in", "sign in");
    let answer = request(
        world.addr,
        Some(&phone.session),
        "GET",
        "/api/status",
        "",
        None,
    );
    assert_eq!(status(&answer), "200", "{answer}");
    let value: Value = serde_json::from_str(body(&answer)).unwrap();
    assert_eq!(value["parks"], json!([]));
    assert!(
        value["parked"].is_array() && value["builds"].is_object(),
        "{value}"
    );
}

#[test]
fn every_method_but_get_and_head_under_api_needs_a_session() {
    let (world, phone) = enrolled("methods");
    let s = Some(phone.session.as_str());
    for method in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS", "post"] {
        for path in [TEST_WRITE, "/api/system", "/api/topics/1/reply"] {
            let answer = request(world.addr, None, method, path, "{}", None);
            refused_with(&answer, "sign_in", "sign in");
            assert_eq!(header(&answer, "cache-control"), Some("no-store"));
        }
    }
    // Nothing about the target is looked at first: `..` is 400 only once
    // the assertion is good.
    let dots = "/api/actions/pause?note=..";
    refused(
        &request(world.addr, s, "POST", dots, "{}", None),
        "needs your passkey",
    );
    let signed = sign(world.addr, &phone, dots, "{}");
    assert_eq!(
        status(&request(world.addr, s, "POST", dots, "{}", Some(&signed))),
        "400"
    );
    // Reads need a reader too (t-1187), but no assertion; nothing outside
    // /api/ needs a session.
    assert_eq!(status(&owner_get(&world, "/api/system")), "200");
    assert_eq!(
        status(&send(world.addr, b"HEAD /api/tickets HTTP/1.1\r\n\r\n")),
        "401"
    );
    assert_eq!(
        status(&request(world.addr, s, "HEAD", "/api/tickets", "", None)),
        "200"
    );
    assert_eq!(
        status(&request(world.addr, None, "POST", "/", "{}", None)),
        "405"
    );
    // Past the tiers, a path with no write route is still not one.
    let assertion = sign(world.addr, &phone, "/api/system", "{}");
    let answer = request(world.addr, s, "POST", "/api/system", "{}", Some(&assertion));
    assert_eq!(status(&answer), "405", "{answer}");
}

/// A write to a path with no route is 404 `not_found` with a session and
/// without one, and with no challenge: it is not refused as wanting the
/// owner's passkey (t-366).
#[test]
fn an_unrouted_write_with_a_session_is_not_found_not_an_auth_error() {
    let (world, phone) = enrolled("unrouted");
    for session in [Some(phone.session.as_str()), None] {
        for path in ["/api/nothing", "/api/topics/1/nothing"] {
            for method in ["POST", "DELETE"] {
                let answer = request(world.addr, session, method, path, "{}", None);
                assert_eq!(status(&answer), "404", "{method} {path}: {answer}");
                let value: Value = serde_json::from_str(body(&answer)).unwrap();
                assert_eq!(value["error"], json!("not_found"), "{answer}");
                assert_eq!(value["ok"], json!(false), "{answer}");
            }
        }
    }
    // A bearer token that is no live session does not come first, and nor
    // does a valid session at a nested path under a prefix with routes.
    for path in [
        "/api/nothing",
        "/api/roles/flywheel/nothing",
        "/api/roles/flywheel/activations/more",
        "/api/direct/flywheel/nothing",
        "/api/pictures/a/b",
        "/api/pictures/",
    ] {
        let expired = send_with(
            world.addr,
            None,
            "POST",
            path,
            "{}",
            "Authorization: Bearer expired\r\n",
        );
        assert_eq!(status(&expired), "404", "bearer {path}: {expired}");
        let answer = request(
            world.addr,
            Some(phone.session.as_str()),
            "POST",
            path,
            "{}",
            None,
        );
        assert_eq!(status(&answer), "404", "{path}: {answer}");
        let value: Value = serde_json::from_str(body(&answer)).unwrap();
        assert_eq!(value["error"], json!("not_found"), "{answer}");
    }
    // A path that has a route still meets its tier first.
    refused_with(
        &request(world.addr, None, "POST", "/api/topics/1/reply", "{}", None),
        "sign_in",
        "sign in",
    );
}

#[test]
fn the_auth_routes_take_json_posts_only_and_cap_waiting_challenges() {
    let (world, phone) = enrolled("auth");
    let s = Some(phone.session.as_str());
    let asked = json!({"method": "POST", "path": TEST_WRITE, "body": "{}"}).to_string();
    let get_it = get(world.addr, "/auth/challenge");
    assert_eq!(status(&get_it), "405");
    assert_eq!(header(&get_it, "allow"), Some("POST"));
    assert_eq!(status(&get(world.addr, "/auth/login")), "405");
    assert_eq!(status(&get(world.addr, "/auth/nothing")), "404");
    let form = format!(
        "POST /auth/challenge HTTP/1.1\r\nOrigin: {}\r\nContent-Type: text/plain\r\n\
         Content-Length: {}\r\n\r\n{asked}",
        origin(world.addr),
        asked.len()
    );
    assert_eq!(status(&send(world.addr, form.as_bytes())), "415");
    let challenge = |body: &str| request(world.addr, s, "POST", "/auth/challenge", body, None);
    assert_eq!(status(&challenge("nonsense")), "400");
    let partial = json!({"method": "POST", "path": TEST_WRITE}).to_string();
    assert_eq!(status(&challenge(&partial)), "400");
    assert_eq!(
        status(&post(world.addr, "/auth/enrol", &json!({"code": "x"}))),
        "400"
    );
    assert_eq!(
        status(&post(world.addr, "/auth/login", &json!({"credential": 1}))),
        "400"
    );

    // Sign-in and write challenges count against one cap.
    for n in 0..crate::store::MAX_CHALLENGES {
        let answer = match n % 2 {
            0 => challenge(&asked),
            _ => post(world.addr, "/auth/login/options", &json!({})),
        };
        assert_eq!(status(&answer), "200");
        assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    }
    assert_eq!(status(&challenge(&asked)), "503");
    let login = post(world.addr, "/auth/login/options", &json!({}));
    assert_eq!(status(&login), "503");
    world.clock.advance(CHALLENGE_LIFE);
    assert_eq!(status(&challenge(&asked)), "200");
}

#[test]
fn a_console_with_no_relying_party_takes_no_writes_and_enrols_nothing() {
    let world = world("no-rp", Duration::from_secs(5));
    refused_with(
        &request(world.addr, None, "POST", TEST_WRITE, "{}", None),
        "sign_in",
        "no passkey set up",
    );
    code(&world, "code", "phone");
    let answer = post(world.addr, "/auth/enrol/options", &json!({"code": "code"}));
    assert_eq!(status(&answer), "404", "{answer}");
    // The enrol page shows this error as it is: it names the app Yard, and
    // "console" only as the config section to set (console-cards.md, The name).
    let error = json_body(&answer)["error"].as_str().unwrap().to_string();
    assert!(error.starts_with("Yard has no passkey set up"), "{error}");
    assert!(
        !error.replace("[console]", "").contains("console"),
        "{error}"
    );
    let write = request(world.addr, None, "POST", TEST_WRITE, "{}", None);
    let error = json_body(&write)["detail"].as_str().unwrap().to_string();
    assert!(error.starts_with("Yard has no passkey set up"), "{error}");
    let answer = post(world.addr, "/auth/login/options", &json!({}));
    assert_eq!(status(&answer), "404", "{answer}");
}

/// The console of `world`, to call [`Console::admit`] and
/// [`Admitted::run`](super::super::passkey::Admitted::run) apart.
fn console(world: &World) -> Console {
    Console {
        config: world.config.clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    }
}

#[test]
fn a_session_that_ends_after_admission_writes_nothing() {
    let (world, phone) = enrolled("ended-mid-write");
    let console = console(&world);
    let hash = crate::service::owner::sha256_hex(phone.session.as_bytes());
    let signed_body = "{}";
    let signed = sign(world.addr, &phone, TEST_WRITE, signed_body);
    for (path, assertion) in [("/api/topics/1/reply", None), (TEST_WRITE, Some(&signed))] {
        let admitted = console
            .admit(&super::super::Request {
                method: "POST",
                path,
                target: path,
                content_type: Some("application/json"),
                assertion: assertion.map(String::as_str),
                challenge: None,
                session: Some(&phone.session),
                fetch: (None, None),
                file_name: None,
                visible: None,
                bearer: false,
                host: None,
                body: signed_body.as_bytes(),
            })
            .unwrap();
        // The owner logs out, or the passkey is revoked, before the write runs.
        world.store.end_session(&hash).unwrap();
        let ran = std::cell::Cell::new(false);
        let refusal = admitted
            .run(&world.store, || {
                ran.set(true);
                Ok((json!({}), None))
            })
            .unwrap_err();
        assert_eq!((refusal.status, refusal.error.as_str()), (401, "sign_in"));
        assert!(!ran.get(), "{path}");
        // Back in, for the next case.
        let expires = Timestamp(world.store.now().0 + 60_000);
        let id = world.store.owner_credentials().unwrap()[0].id;
        world.store.new_session(&hash, id, expires).unwrap();
    }
    // The signed one's challenge was not used up.
    let s = Some(phone.session.as_str());
    let answer = request(
        world.addr,
        s,
        "POST",
        TEST_WRITE,
        signed_body,
        Some(&signed),
    );
    assert_eq!(status(&answer), "200", "{answer}");
}

#[test]
fn the_relying_party_needs_a_secure_origin_that_matches_its_id() {
    let console = |rp_id: Option<&str>, origin: Option<&str>| crate::config::Console {
        listen: "127.0.0.1:1".parse().unwrap(),
        rp_id: rp_id.map(str::to_string),
        origin: origin.map(str::to_string),
        session_days: 7,
        signed_writes: false,
        triage: Some("surveyor".to_string()),
        yardd_replies_to: None,
        app_reports: None,
        workflow_diff_max_lines: crate::config::DEFAULT_WORKFLOW_DIFF_MAX_LINES,
        silent_minutes: crate::config::DEFAULT_SILENT_MINUTES,
        stuck_minutes: crate::config::DEFAULT_STUCK_MINUTES,
        start_command: None,
        pages: true,
        file_max_bytes: 10_000_000,
        files_max_total_bytes: 5_000_000_000,
        file_kinds: crate::store::FileKind::ALL.to_vec(),
        file_script_hosts: vec!["cdnjs.cloudflare.com".to_string()],
        time_zone: None,
        app_ids: Vec::new(),
        push_hosts: crate::config::DEFAULT_PUSH_HOSTS
            .iter()
            .map(|h| h.to_string())
            .collect(),
        push_contact: None,
        apns_key_file: None,
        apns_key_id: None,
        apns_team_id: None,
        apns_topic: None,
    };
    assert!(relying_party(&console(None, None)).unwrap().is_none());
    let no_passkeys = console(None, Some("https://box.example.ts.net"));
    assert!(relying_party(&no_passkeys).unwrap().is_none());
    for (rp_id, origin) in [
        ("localhost", "http://localhost:7878"),
        ("box.example.ts.net", "https://box.example.ts.net"),
        ("example.ts.net", "https://box.example.ts.net"),
    ] {
        let built = relying_party(&console(Some(rp_id), Some(origin)));
        assert!(built.unwrap().is_some(), "{rp_id} {origin}");
    }
    for (rp_id, origin, why) in [
        (Some("localhost"), None, "needs [console] origin"),
        (
            Some("box.example.ts.net"),
            Some("http://box.example.ts.net"),
            "not a secure context",
        ),
        (
            Some("127.0.0.1"),
            Some("http://127.0.0.1:7878"),
            "not a secure context",
        ),
        (
            Some("other.example"),
            Some("https://box.example.ts.net"),
            "is not the host",
        ),
        (
            Some("box.example.ts.net"),
            Some("box.example.ts.net"),
            "origin",
        ),
    ] {
        let error = relying_party(&console(rp_id, origin)).err().unwrap();
        assert!(error.contains(why), "{error}");
    }
    let never = crate::config::Console {
        session_days: 0,
        ..console(Some("localhost"), Some("http://localhost:7878"))
    };
    let error = relying_party(&never).err().unwrap();
    assert!(error.contains("session_days"), "{error}");
}

#[test]
fn system_lists_live_passkeys_newest_first_with_their_kind() {
    let (world, _phone) = enrolled("system-passkeys");
    let key = Authenticator::new(9);
    code(&world, "fghij-67890", "key");
    let answer = enrol(world.addr, &key, "fghij-67890");
    assert_eq!(status(&answer), "200", "{answer}");
    let passkeys = json_body(&owner_get(&world, "/api/system"))["passkeys"].clone();
    let labels: Vec<&str> = passkeys
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["key", "phone"]);
    // The browser reported `internal` among the transports.
    assert_eq!(passkeys[1]["kind"], "built_in");
    assert_eq!(passkeys[1]["created_at"], world.store.now().0);
    assert!(passkeys[1]["last_used_at"].is_i64(), "{passkeys}");
    assert!(passkeys[0]["last_used_at"].is_null());
    // Each is addressed by its row id, which `POST /api/passkeys/{id}` takes (D-326-3).
    let ids: Vec<i64> = world
        .store
        .owner_credentials()
        .unwrap()
        .iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(passkeys[0]["id"], ids[1]);
    assert_eq!(passkeys[1]["id"], ids[0]);

    let id = world.store.owner_credentials().unwrap()[1].id;
    world.store.revoke_owner_credential(id, "admin").unwrap();
    let passkeys = json_body(&owner_get(&world, "/api/system"))["passkeys"].clone();
    assert_eq!(passkeys.as_array().unwrap().len(), 1);
    assert_eq!(passkeys[0]["label"], "phone");
}

#[test]
fn system_orders_passkeys_by_creation_time_when_the_clock_stepped_back() {
    let (world, _phone) = enrolled("system-passkeys-clock");
    let phone_at = world.store.now();
    world.clock.step(Timestamp(phone_at.0 - 3_600_000));
    code(&world, "fghij-67890", "older");
    let answer = enrol(world.addr, &Authenticator::new(9), "fghij-67890");
    assert_eq!(status(&answer), "200", "{answer}");
    let passkeys = json_body(&owner_get(&world, "/api/system"))["passkeys"].clone();
    let labels: Vec<&str> = passkeys
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["phone", "older"]);
}

#[test]
fn a_passkeys_kind_follows_its_stored_transports() {
    let kind = |transports: &str| {
        super::super::passkey::kind(&format!(r#"{{"cred":{{"transports":{transports}}}}}"#))
    };
    assert_eq!(kind(r#"["internal","hybrid"]"#), "built_in");
    assert_eq!(kind(r#"["hybrid"]"#), "separate");
    assert_eq!(kind(r#"["usb","nfc"]"#), "separate");
    assert_eq!(kind("[]"), "unknown");
    assert_eq!(kind("null"), "unknown");
    assert_eq!(super::super::passkey::kind("{}"), "unknown");
}

#[test]
fn the_origin_read_needs_no_session_and_names_the_configured_origin() {
    let world = world_with_passkeys("origin");
    let answer = get(world.addr, "/auth/origin");
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(json_body(&answer), json!({ "origin": origin(world.addr) }));
    assert_eq!(status(&post(world.addr, "/auth/origin", &json!({}))), "405");
    let other = send(
        world.addr,
        b"GET /auth/origin HTTP/1.1\r\nHost: attacker.example\r\n\r\n",
    );
    assert_eq!(status(&other), "421");

    let bare = super::world("origin-unset", std::time::Duration::from_secs(5));
    assert_eq!(
        json_body(&get(bare.addr, "/auth/origin")),
        json!({ "origin": null })
    );
}

/// Send a JSON `body` with `method` and the header lines `head` alone: no
/// `Origin` and no cookie unless `head` has them.
fn raw(addr: SocketAddr, method: &str, path: &str, head: &str, body: &str) -> String {
    let text = format!(
        "{method} {path} HTTP/1.1\r\nContent-Type: application/json\r\n{head}\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    send(addr, text.as_bytes())
}

/// Sign `authenticator` in asking for a token: the token.
fn token_for(addr: SocketAddr, authenticator: &Authenticator) -> String {
    let credential = login_assertion(addr, authenticator);
    let body = json!({ "credential": credential, "token": true });
    let answer = post(addr, "/auth/login", &body);
    assert_eq!(status(&answer), "200", "{answer}");
    json_body(&answer)["token"].as_str().unwrap().to_string()
}

const FOREIGN: &str = "Origin: https://evil.example\r\n";

#[test]
fn a_sign_in_that_asks_for_a_token_gets_one_and_no_cookie() {
    let (world, phone) = enrolled("token-login");
    let credential = login_assertion(world.addr, &phone);
    let body = json!({ "credential": credential, "token": true });
    let answer = post(world.addr, "/auth/login", &body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(header(&answer, "set-cookie"), None, "{answer}");
    let answer = json_body(&answer);
    let token = answer["token"].as_str().unwrap();
    assert_eq!(answer["expires_at"], world.store.now().0 + 7 * 86_400_000);
    assert_eq!(answer["text"], "Signed in with phone");
    // A new session like the cookie's, kept by its hash only.
    assert_eq!(URL_SAFE_NO_PAD.decode(token).unwrap().len(), 32);
    assert_ne!(token, phone.session);
    let hash = crate::service::owner::sha256_hex(token.as_bytes());
    assert_eq!(world.store.session(&hash).unwrap().unwrap().label, "phone");
    assert!(world.store.session(token).unwrap().is_none());

    // `"token": false` is today's sign-in, with its cookie.
    let credential = login_assertion(world.addr, &phone);
    let body = json!({ "credential": credential, "token": false });
    let answer = post(world.addr, "/auth/login", &body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert!(json_body(&answer).get("token").is_none(), "{answer}");
    let cookie = header(&answer, "set-cookie").unwrap();
    assert!(cookie.starts_with("yard_session="), "{cookie}");
    let credential = login_assertion(world.addr, &phone);
    let answer = post(
        world.addr,
        "/auth/login",
        &json!({ "credential": credential, "token": "yes" }),
    );
    assert_eq!(status(&answer), "400", "{answer}");
}

#[test]
fn a_bearer_token_is_the_session_wherever_the_cookie_is_and_skips_the_origin_rule() {
    let (world, phone) = enrolled_with("bearer", false);
    let addr = world.addr;
    let token = token_for(addr, &phone);
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let reply = r#"{"text": "hi"}"#;
    let to = "/api/topics/999/reply";
    // Past the session check to the write, which finds no post: from
    // another site, and with no Origin at all.
    for head in [format!("{bearer}{FOREIGN}"), bearer.clone()] {
        let answer = raw(addr, "POST", to, &head, reply);
        assert_eq!(status(&answer), "404", "{head}: {answer}");
    }
    assert_eq!(status(&raw(addr, "GET", "/api/nav", &bearer, "")), "200");

    // Every other rule on a write stands: a one-use write needs its challenge.
    let foreign = format!("{bearer}{FOREIGN}");
    refused_with(
        &raw(addr, "POST", TEST_WRITE, &foreign, "{}"),
        "challenge_required",
        "one-use challenge",
    );
    let asked = json!({"method": "POST", "path": TEST_WRITE, "body": "{}"}).to_string();
    let issued = raw(addr, "POST", "/auth/challenge", &foreign, &asked);
    assert_eq!(status(&issued), "200", "{issued}");
    let id = json_body(&issued)["id"].as_str().unwrap().to_string();
    let head = format!("{foreign}X-Yard-Challenge: {id}\r\n");
    let answer = raw(addr, "POST", TEST_WRITE, &head, "{}");
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(json_body(&answer)["by"], "phone");

    // A bad bearer is 401 even with a good cookie and Origin, for a write
    // and a read alike: the cookie is not read.
    let cookie = format!("Cookie: yard_session={}\r\n", phone.session);
    let good_origin = format!("Origin: {}\r\n", origin(addr));
    for bad in ["Bearer nope", "Bearer", "bearer  "] {
        let head = format!("Authorization: {bad}\r\n{cookie}{good_origin}");
        refused_with(&raw(addr, "POST", to, &head, reply), "sign_in", "bearer");
        let answer = raw(addr, "GET", "/api/nav", &head, "");
        assert_eq!(status(&answer), "401", "{bad}: {answer}");
    }
    // The cookie alone still works; with no bearer, a foreign Origin is 403.
    let head = format!("{cookie}{good_origin}");
    assert_eq!(status(&raw(addr, "POST", to, &head, reply)), "404");
    let head = format!("{cookie}{FOREIGN}");
    assert_eq!(status(&raw(addr, "POST", to, &head, reply)), "403");
    assert_eq!(status(&raw(addr, "POST", to, FOREIGN, reply)), "403");
}

#[test]
fn a_bearer_signed_write_needs_an_assertion_bound_to_the_bearer_session() {
    let (world, phone) = enrolled("bearer-signed");
    let addr = world.addr;
    let token = token_for(addr, &phone);
    let bearer = format!("Authorization: Bearer {token}\r\n");
    let foreign = format!("{bearer}{FOREIGN}");
    let body = r#"{"text": "héllo"}"#;

    // No assertion: refused, with or without an Origin.
    for head in [&bearer, &foreign] {
        refused(
            &raw(addr, "POST", TEST_WRITE, head, body),
            "needs your passkey",
        );
    }

    // A challenge asked for with the bearer, signed by the passkey.
    let ask_with_bearer = |head: &str| {
        let asked = json!({"method": "POST", "path": TEST_WRITE, "body": body}).to_string();
        let options = raw(addr, "POST", "/auth/challenge", head, &asked);
        assert_eq!(status(&options), "200", "{options}");
        phone.get(&json_body(&options), &origin(addr))
    };
    let assertion = ask_with_bearer(&foreign);
    let with = format!("{foreign}X-Yard-Assertion: {assertion}\r\n");
    let answer = raw(addr, "POST", TEST_WRITE, &with, body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(
        json_body(&answer),
        json!({"ok": true, "by": "phone", "signed": true})
    );
    // Replayed: the challenge was consumed.
    refused(
        &raw(addr, "POST", TEST_WRITE, &with, body),
        "expired or was used",
    );

    // A challenge issued to the cookie session is not the bearer's.
    let assertion = sign(addr, &phone, TEST_WRITE, body);
    let with = format!("{bearer}X-Yard-Assertion: {assertion}\r\n");
    let answer = raw(addr, "POST", TEST_WRITE, &with, body);
    assert_eq!(status(&answer), "401", "{answer}");
    assert_eq!(json_body(&answer)["error"], "assertion_required");

    // And the reverse: the bearer's challenge does not run on the cookie.
    let assertion = ask_with_bearer(&bearer);
    let answer = request(
        addr,
        Some(&phone.session),
        "POST",
        TEST_WRITE,
        body,
        Some(&assertion),
    );
    assert_eq!(status(&answer), "401", "{answer}");
    assert_eq!(json_body(&answer)["error"], "assertion_required");
}

#[test]
fn a_role_or_worker_token_is_no_console_session_and_a_session_is_no_command_token() {
    let (world, phone) = enrolled("bearer-kinds");
    let addr = world.addr;
    for (identity, value) in [
        ("role:surveyor", "yard_role_testtokenfortheconsole"),
        ("worker:lane-host", "yard_worker_testtokenfortheconsole"),
    ] {
        let new = crate::store::NewToken {
            identity: identity.to_string(),
            hash: crate::service::actor::hash(value),
            scope: json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        world.store.issue_token(&new, "admin").unwrap();
        let head = format!("Authorization: Bearer {value}\r\n");
        let answer = raw(addr, "POST", "/api/topics/999/reply", &head, "{}");
        refused_with(&answer, "sign_in", "bearer");
    }
    let token = token_for(addr, &phone);
    let cli =
        crate::cli::Cli::try_parse_from(["yard", "--config", "unused.toml", "status"]).unwrap();
    let status_body = serde_json::to_string(&crate::cli::request(&cli.command).unwrap()).unwrap();
    let head = format!("Authorization: Bearer {token}\r\n");
    let answer = raw(addr, "POST", COMMAND, &head, &status_body);
    assert_eq!(status(&answer), "401", "{answer}");
    assert_eq!(body(&answer), r#"{"error":"unauthorized"}"#);
}

#[test]
fn a_token_session_ends_at_logout_at_session_days_and_on_revoke() {
    let (world, phone) = enrolled("token-ends");
    let addr = world.addr;
    let reply = r#"{"text": "hi"}"#;
    let to = "/api/topics/999/reply";
    let works = |token: &str| {
        let head = format!("Authorization: Bearer {token}\r\n");
        status(&raw(addr, "POST", to, &head, reply)) == "404"
    };

    // Logout sent with the token ends it, sets no cookie, and leaves the
    // cookie's session.
    let token = token_for(addr, &phone);
    assert!(works(&token));
    let head = format!("Authorization: Bearer {token}\r\n");
    let answer = raw(addr, "POST", "/auth/logout", &head, "{}");
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(header(&answer, "set-cookie"), None, "{answer}");
    assert!(!works(&token));
    let s = Some(phone.session.as_str());
    assert_eq!(status(&request(addr, s, "POST", to, reply, None)), "404");

    let token = token_for(addr, &phone);
    world.clock.advance(Duration::from_secs(7 * 86_400 - 1));
    assert!(works(&token));
    world.clock.advance(Duration::from_secs(1));
    assert!(!works(&token));

    let token = token_for(addr, &phone);
    assert!(works(&token));
    let id = world.store.owner_credentials().unwrap()[0].id;
    world.store.revoke_owner_credential(id, "admin").unwrap();
    assert!(!works(&token));
}

#[test]
fn a_preflight_naming_authorization_is_granted_nothing() {
    let (world, _phone) = enrolled("preflight");
    let addr = world.addr;
    let asks = "Access-Control-Request-Method: POST\r\n\
                Access-Control-Request-Headers: authorization, content-type\r\n";
    for from in [FOREIGN.to_string(), format!("Origin: {}\r\n", origin(addr))] {
        let head = format!("{from}{asks}");
        let answer = raw(addr, "OPTIONS", "/api/topics/1/reply", &head, "");
        assert!(
            !answer.to_ascii_lowercase().contains("access-control-allow"),
            "{answer}"
        );
    }
}

/// t-522 reproducer: the app's assertion carries `https://<rp_id>` with no
/// port, the origin Apple writes for an app tied to the domain. With
/// `[console] app_ids` set, a sign-in that asks for a token must verify.
#[test]
fn an_app_assertion_with_the_origin_without_a_port_signs_in_for_a_token() {
    let world = world_with_passkeys("app-origin");
    let mut config = world.config.clone();
    config.console.as_mut().unwrap().app_ids = vec!["ABCDE12345.com.example.yard".to_string()];
    let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    std::thread::spawn(move || console.serve(listener));
    // The credential is made on the console's own origin (it has a port).
    let phone = Authenticator::new(7);
    code(&world, "abcde-12345", "phone");
    let options = post(
        addr,
        "/auth/enrol/options",
        &json!({ "code": "abcde-12345" }),
    );
    let credential = phone.create(&json_body(&options), &origin(world.addr));
    let body = json!({"code": "abcde-12345", "credential": credential});
    assert_eq!(status(&post(addr, "/auth/enrol", &body)), "200");
    // The app signs in: origin `https://localhost`, no port.
    let options = post(addr, "/auth/login/options", &json!({}));
    let assertion = phone.get(&json_body(&options), "https://localhost");
    let credential: Value = serde_json::from_slice(&STANDARD.decode(assertion).unwrap()).unwrap();
    let answer = post(
        addr,
        "/auth/login",
        &json!({ "credential": credential, "token": true }),
    );
    assert_eq!(status(&answer), "200", "{answer}");
}

/// A console like `world`'s, serving with `[console] app_ids` set, and a
/// passkey enrolled and signed in on its own origin (it has a port).
fn app_console(world: &World) -> (SocketAddr, String, Authenticator) {
    let mut config = world.config.clone();
    config.console.as_mut().unwrap().app_ids = vec!["ABCDE12345.com.example.yard".to_string()];
    let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    std::thread::spawn(move || console.serve(listener));
    // The page is the console's own origin, the world's address.
    let page = origin(world.addr);
    let mut phone = Authenticator::new(7);
    code(world, "abcde-12345", "phone");
    let options = post(
        addr,
        "/auth/enrol/options",
        &json!({ "code": "abcde-12345" }),
    );
    let credential = phone.create(&json_body(&options), &page);
    let body = json!({"code": "abcde-12345", "credential": credential});
    assert_eq!(status(&post(addr, "/auth/enrol", &body)), "200");
    let (answer, session) = login(addr, &assertion_from(addr, &phone, &page));
    assert_eq!(status(&answer), "200", "{answer}");
    phone.session = session.unwrap();
    (addr, page, phone)
}

/// A sign-in refused because its assertion did not verify.
fn unverified(answer: &str) {
    assert_eq!(status(answer), "401", "{answer}");
    assert!(body(answer).contains("did not verify"), "{answer}");
}

/// A sign-in assertion from `authenticator` made at `at`.
fn assertion_from(addr: SocketAddr, authenticator: &Authenticator, at: &str) -> Value {
    let options = post(addr, "/auth/login/options", &json!({}));
    assert_eq!(status(&options), "200", "{options}");
    let assertion = authenticator.get(&json_body(&options), at);
    serde_json::from_slice(&STANDARD.decode(assertion).unwrap()).unwrap()
}

/// t-522, D-2608 (b): a page at `https://<rp_id>` gets no sign-in
/// challenge while the console's origin has a port.
#[test]
fn a_sign_in_begin_request_from_the_origin_without_a_port_is_refused() {
    let world = world_with_passkeys("app-origin-begin");
    let (addr, _, _) = app_console(&world);
    let head = "Origin: https://localhost\r\n";
    let answer = raw(addr, "POST", "/auth/login/options", head, "{}");
    assert_eq!(status(&answer), "403", "{answer}");
}

/// t-522, D-2608 (b): `https://<rp_id>` verifies only for a sign-in that
/// asks for a token, only while `[console] app_ids` is set. A cookie
/// sign-in and the step-up check stay held to `[console] origin`, and any
/// other origin is refused as before.
#[test]
fn the_origin_without_a_port_verifies_only_for_a_token_sign_in_with_app_ids() {
    let world = world_with_passkeys("app-origin-only");
    let (addr, page, phone) = app_console(&world);
    let app = "https://localhost";

    // A cookie sign-in from the app's origin.
    let credential = assertion_from(addr, &phone, app);
    let (answer, session) = login(addr, &credential);
    unverified(&answer);
    assert_eq!(session, None);

    // Any other origin, for a token.
    let https_page = page.replace("http://", "https://");
    for at in [
        "https://evil.example",
        "http://localhost",
        https_page.as_str(),
    ] {
        let credential = assertion_from(addr, &phone, at);
        let body = json!({ "credential": credential, "token": true });
        unverified(&post(addr, "/auth/login", &body));
    }

    // The step-up check over a write.
    let s = Some(phone.session.as_str());
    let body = r#"{"text": "hi"}"#;
    let options = ask(addr, &phone.session, TEST_WRITE, body);
    let assertion = phone.get(&options, app);
    let answer = request(addr, s, "POST", TEST_WRITE, body, Some(&assertion));
    refused(&answer, "did not verify");

    // With `[console] app_ids` unset, not even for a token.
    let (plain, plain_phone) = enrolled("app-origin-unset");
    let credential = assertion_from(plain.addr, &plain_phone, app);
    let body = json!({ "credential": credential, "token": true });
    unverified(&post(plain.addr, "/auth/login", &body));

    // The app's origin, for a token, with app_ids set.
    let credential = assertion_from(addr, &phone, app);
    let body = json!({ "credential": credential, "token": true });
    let answer = post(addr, "/auth/login", &body);
    assert_eq!(status(&answer), "200", "{answer}");
}

/// t-522, D-2608 (b): with the console's origin `https://<rp_id>:<port>`, a
/// begin request from its own origin reaches a challenge, and one from
/// `https://<rp_id>` alone (the same scheme, no port) is refused.
#[test]
fn a_sign_in_begin_request_differing_only_in_the_port_is_refused() {
    let world = world_with_passkeys("app-origin-https-port");
    // A passkey, enrolled on the world's own console, so a challenge can issue.
    code(&world, "abcde-12345", "phone");
    let answer = enrol(world.addr, &Authenticator::new(7), "abcde-12345");
    assert_eq!(status(&answer), "200", "{answer}");
    let mut config = world.config.clone();
    let console = config.console.as_mut().unwrap();
    console.app_ids = vec!["ABCDE12345.com.example.yard".to_string()];
    console.origin = Some("https://localhost:8443".to_string());
    let listener = bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = listener.local_addr().unwrap();
    let console = Console {
        config: config.into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(5),
    };
    std::thread::spawn(move || console.serve(listener));
    let begin = |origin: &str| {
        let head = format!("Origin: {origin}\r\n");
        raw(addr, "POST", "/auth/login/options", &head, "{}")
    };
    let own = begin("https://localhost:8443");
    assert_eq!(status(&own), "200", "{own}");
    let bare = begin("https://localhost");
    assert_eq!(status(&bare), "403", "{bare}");
}

/// D-790-1: while `[console] app_ids` is set, the app enrols from
/// `https://<rp_id>`, the origin its sign-in comes from: a credential made
/// there with a good code is stored.
#[test]
fn enrolment_from_the_origin_without_a_port_is_taken_while_app_ids_is_set() {
    let world = world_with_passkeys("app-origin-enrol");
    let (addr, _, _) = app_console(&world);
    let before = world.store.owner_credentials().unwrap().len();
    let tablet = Authenticator::new(9);
    code(&world, "fghjk-23456", "tablet");
    let options = post(
        addr,
        "/auth/enrol/options",
        &json!({ "code": "fghjk-23456" }),
    );
    assert_eq!(status(&options), "200", "{options}");
    let credential = tablet.create(&json_body(&options), "https://localhost");
    let body = json!({ "code": "fghjk-23456", "credential": credential });
    let answer = post(addr, "/auth/enrol", &body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(world.store.owner_credentials().unwrap().len(), before + 1);
}

/// D-790-1: with `[console] app_ids` empty, a credential made at
/// `https://<rp_id>` is refused (400), stores nothing and leaves the code
/// good: one made at the console's own origin is then stored.
#[test]
fn enrolment_from_the_origin_without_a_port_is_refused_while_app_ids_is_empty() {
    let world = world_with_passkeys("app-origin-enrol-unset");
    let addr = world.addr;
    assert!(world.config.console.as_ref().unwrap().app_ids.is_empty());
    let before = world.store.owner_credentials().unwrap().len();
    let tablet = Authenticator::new(9);
    code(&world, "fghjk-23456", "tablet");
    let options = post(
        addr,
        "/auth/enrol/options",
        &json!({ "code": "fghjk-23456" }),
    );
    assert_eq!(status(&options), "200", "{options}");
    let credential = tablet.create(&json_body(&options), "https://localhost");
    let body = json!({ "code": "fghjk-23456", "credential": credential });
    let answer = post(addr, "/auth/enrol", &body);
    assert_eq!(status(&answer), "400", "{answer}");
    assert_eq!(world.store.owner_credentials().unwrap().len(), before);
    // The code is not spent by the refusal: the console's origin succeeds.
    let answer = enrol(addr, &tablet, "fghjk-23456");
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(world.store.owner_credentials().unwrap().len(), before + 1);
}

const VERIFIER: [u8; 32] = [9; 32];

/// The challenge an app makes of [`VERIFIER`].
fn app_challenge(verifier: &[u8; 32]) -> String {
    URL_SAFE_NO_PAD.encode(digest(&SHA256, verifier))
}

/// The app's start of a request.
fn start(addr: SocketAddr, challenge: &str) -> String {
    let body = json!({"challenge": challenge, "name": "Yard on box"});
    post(addr, "/auth/approve/start", &body)
}

/// The page's assertion for a waiting request, as `/auth/approve` takes it.
fn approval(addr: SocketAddr, phone: &Authenticator, challenge: &str) -> Value {
    let body = json!({"challenge": challenge, "name": "Yard on box"});
    let options = post(addr, "/auth/approve/options", &body);
    assert_eq!(status(&options), "200", "{options}");
    let assertion = phone.get(&json_body(&options), &origin(addr));
    let credential: Value = serde_json::from_slice(&STANDARD.decode(assertion).unwrap()).unwrap();
    json!({"challenge": challenge, "name": "Yard on box", "credential": credential})
}

/// Start and approve a request for `verifier`: the one-time code.
fn approved(addr: SocketAddr, phone: &Authenticator, verifier: &[u8; 32]) -> String {
    let challenge = app_challenge(verifier);
    assert_eq!(status(&start(addr, &challenge)), "200");
    let body = approval(addr, phone, &challenge);
    let answer = post(addr, "/auth/approve", &body);
    assert_eq!(status(&answer), "200", "{answer}");
    json_body(&answer)["code"].as_str().unwrap().to_string()
}

fn collect(addr: SocketAddr, code: &str, verifier: &[u8; 32]) -> String {
    let body = json!({"code": code, "verifier": URL_SAFE_NO_PAD.encode(verifier)});
    post(addr, "/auth/collect", &body)
}

#[test]
fn an_approved_app_collects_one_session_and_the_link_approves_once() {
    let (world, _) = enrolled("app-approval");
    let addr = world.addr;
    // The approver is a second passkey, so that the session's is told apart.
    let tablet = Authenticator::new(9);
    code(&world, "fghjk-23456", "tablet");
    assert_eq!(status(&enrol(addr, &tablet, "fghjk-23456")), "200");
    let challenge = app_challenge(&VERIFIER);
    let now = world.store.now().0;
    let started = start(addr, &challenge);
    assert_eq!(status(&started), "200", "{started}");
    assert_eq!(json_body(&started)["expires_at"], now + 300_000);
    assert_eq!(status(&start(addr, &challenge)), "409");

    let body = approval(addr, &tablet, &challenge);
    let answer = post(addr, "/auth/approve", &body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(header(&answer, "set-cookie"), None, "{answer}");
    assert_eq!(json_body(&answer)["expires_at"], now + 60_000);
    let code = json_body(&answer)["code"].as_str().unwrap().to_string();
    assert_eq!(status(&post(addr, "/auth/approve", &body)), "410");
    // Nor does the approved challenge start again.
    assert_eq!(status(&start(addr, &challenge)), "410");
    // The code is kept by its hash alone.
    assert!(world.store.take_app_approval(&code).unwrap().is_none());

    let collected = collect(addr, &code, &VERIFIER);
    assert_eq!(status(&collected), "200", "{collected}");
    assert_eq!(header(&collected, "set-cookie"), None, "{collected}");
    let token = json_body(&collected)["token"].as_str().unwrap().to_string();
    let bearer = format!("Authorization: Bearer {token}\r\n");
    assert_eq!(status(&raw(addr, "GET", "/api/nav", &bearer, "")), "200");
    assert!(world.store.session(&token).unwrap().is_none());
    assert_eq!(status(&collect(addr, &code, &VERIFIER)), "401");

    // Revoking the passkey that approved ends the app's session.
    let passkeys = world.store.owner_credentials().unwrap();
    let id = passkeys.iter().find(|p| p.label == "tablet").unwrap().id;
    assert!(world.store.revoke_owner_credential(id, "admin").unwrap());
    assert_eq!(status(&raw(addr, "GET", "/api/nav", &bearer, "")), "401");
}

#[test]
fn a_code_is_spent_by_a_wrong_verifier_and_dies_with_time_or_its_passkey() {
    let (world, phone) = enrolled("app-collect-refused");
    let addr = world.addr;

    let code = approved(addr, &phone, &VERIFIER);
    assert_eq!(status(&collect(addr, &code, &[1; 32])), "401");
    assert_eq!(status(&collect(addr, &code, &VERIFIER)), "401");

    // So is it by a verifier that is malformed or missing.
    for (seed, mut body) in [(2, json!({"verifier": "short"})), (3, json!({}))] {
        let code = approved(addr, &phone, &[seed; 32]);
        body["code"] = json!(code);
        assert_eq!(status(&post(addr, "/auth/collect", &body)), "400");
        assert_eq!(status(&collect(addr, &code, &[seed; 32])), "401");
    }

    let code = approved(addr, &phone, &[4; 32]);
    world.clock.advance(Duration::from_secs(60));
    assert_eq!(status(&collect(addr, &code, &[4; 32])), "401");

    let code = approved(addr, &phone, &[5; 32]);
    let id = world.store.owner_credentials().unwrap()[0].id;
    assert!(world.store.revoke_owner_credential(id, "admin").unwrap());
    assert_eq!(status(&collect(addr, &code, &[5; 32])), "401");
}

#[test]
fn a_code_ends_with_its_request_when_that_is_sooner() {
    let (world, phone) = enrolled("app-code-request-end");
    let addr = world.addr;
    let challenge = app_challenge(&VERIFIER);
    let now = world.store.now().0;
    assert_eq!(status(&start(addr, &challenge)), "200");
    world.clock.advance(Duration::from_secs(280));
    let body = approval(addr, &phone, &challenge);
    let answer = post(addr, "/auth/approve", &body);
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(json_body(&answer)["expires_at"], now + 300_000);
    let code = json_body(&answer)["code"].as_str().unwrap().to_string();
    world.clock.advance(Duration::from_secs(20));
    assert_eq!(status(&collect(addr, &code, &VERIFIER)), "401");
}

#[test]
fn an_approval_needs_a_waiting_request_and_an_assertion_made_for_it() {
    let (world, phone) = enrolled("app-approve-refused");
    let addr = world.addr;
    let challenge = app_challenge(&VERIFIER);
    let other = app_challenge(&[1; 32]);
    let asked = json!({"challenge": challenge, "name": "Yard on box"});
    assert_eq!(status(&post(addr, "/auth/approve/options", &asked)), "410");
    assert_eq!(status(&start(addr, "short")), "400");
    let long = json!({"challenge": challenge, "name": "n".repeat(65)});
    assert_eq!(status(&post(addr, "/auth/approve/start", &long)), "400");

    assert_eq!(status(&start(addr, &challenge)), "200");
    assert_eq!(status(&start(addr, &other)), "200");
    let refused = |body: &Value| {
        let answer = post(addr, "/auth/approve", body);
        assert_eq!(status(&answer), "401", "{answer}");
    };
    // A sign-in's assertion does not approve, and an approval's does not
    // sign in; nor does one for another app's request.
    let mut body = asked.clone();
    body["credential"] = login_assertion(addr, &phone);
    refused(&body);
    let mut body = approval(addr, &phone, &challenge);
    let (answer, session) = login(addr, &body["credential"]);
    assert_eq!((status(&answer), session), ("401", None), "{answer}");
    body["challenge"] = json!(other);
    refused(&body);

    // An assertion still good when its request runs out does not come back
    // with it: the challenge is not started again.
    world.clock.advance(Duration::from_secs(290));
    let body = approval(addr, &phone, &challenge);
    world.clock.advance(Duration::from_secs(10));
    assert_eq!(status(&start(addr, &challenge)), "410");
    assert_eq!(status(&post(addr, "/auth/approve", &body)), "410");
}

#[test]
fn an_approval_from_the_origin_without_a_port_is_refused_with_app_ids() {
    let world = world_with_passkeys("app-approve-origin");
    let (addr, page, phone) = app_console(&world);
    let challenge = app_challenge(&VERIFIER);
    assert_eq!(status(&start(addr, &challenge)), "200");
    let approve_at = |at: &str| {
        let asked = json!({"challenge": challenge, "name": "Yard on box"});
        let options = post(addr, "/auth/approve/options", &asked);
        assert_eq!(status(&options), "200", "{options}");
        let assertion = phone.get(&json_body(&options), at);
        let mut body = asked;
        body["credential"] = serde_json::from_slice(&STANDARD.decode(assertion).unwrap()).unwrap();
        post(addr, "/auth/approve", &body)
    };
    unverified(&approve_at("https://localhost"));
    let answer = approve_at(&page);
    assert_eq!(status(&answer), "200", "{answer}");
}
