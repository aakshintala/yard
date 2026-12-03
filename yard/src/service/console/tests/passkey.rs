//! The owner's passkey through a socket: enrolment with a code, and the
//! guard on every write, against [`TEST_WRITE`], a write route only the
//! tests have. The authenticator is a throwaway P-256 key made per test;
//! the topic write tests enrol and sign with it too.

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};

use super::*;
use crate::service::owner::code_hash;

const USER_PRESENT: u8 = 0x01;
const USER_VERIFIED: u8 = 0x04;
const ATTESTED: u8 = 0x40;

/// A passkey in software: what a phone's authenticator does, with no
/// attestation. `counter` is the signature counter it reports next.
pub(super) struct Authenticator {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    id: Vec<u8>,
    counter: u32,
    flags: u8,
}

impl Authenticator {
    fn new(id: u8) -> Authenticator {
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        Authenticator {
            key: EcdsaKeyPair::from_pkcs8(alg, pkcs8.as_ref(), &rng).unwrap(),
            rng,
            id: vec![id; 16],
            counter: 0,
            flags: USER_PRESENT | USER_VERIFIED,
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

fn origin(addr: SocketAddr) -> String {
    format!("http://localhost:{}", addr.port())
}

/// Send `body` as JSON with `method`, with the assertion header when given.
pub(super) fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: &str,
    assertion: Option<&str>,
) -> String {
    let assertion = assertion.map_or(String::new(), |a| format!("X-Yard-Assertion: {a}\r\n"));
    let text = format!(
        "{method} {path} HTTP/1.1\r\nOrigin: {}\r\nContent-Type: application/json\r\n{assertion}\
         Content-Length: {}\r\n\r\n{body}",
        origin(addr),
        body.len()
    );
    send(addr, text.as_bytes())
}

fn post(addr: SocketAddr, path: &str, body: &Value) -> String {
    request(addr, "POST", path, &body.to_string(), None)
}

fn json_body(answer: &str) -> Value {
    serde_json::from_str(body(answer)).unwrap()
}

/// A code as `yard owner enroll` stores it, good for 10 minutes.
fn code(world: &World, code: &str, label: &str) {
    let expires = Timestamp(world.store.now().0 + 600_000);
    world
        .store
        .new_enrolment(&code_hash(code), label, expires, "admin")
        .unwrap();
}

/// Trade `code` for a passkey on `authenticator`; the answer to the last step.
fn enrol(addr: SocketAddr, authenticator: &Authenticator, code: &str) -> String {
    let options = post(addr, "/auth/enrol/options", &json!({ "code": code }));
    if status(&options) != "200" {
        return options;
    }
    let credential = authenticator.create(&json_body(&options), &origin(addr));
    let body = json!({"code": code, "credential": credential});
    post(addr, "/auth/enrol", &body)
}

/// A world whose owner has the passkey `phone` on the returned authenticator.
pub(super) fn enrolled(name: &str) -> (World, Authenticator) {
    let world = world_with_passkeys(name);
    let phone = Authenticator::new(7);
    code(&world, "abcde-12345", "phone");
    let answer = enrol(world.addr, &phone, "abcde-12345");
    assert_eq!(status(&answer), "200", "{answer}");
    (world, phone)
}

/// Ask for a challenge for one write and sign it.
pub(super) fn sign(
    addr: SocketAddr,
    authenticator: &Authenticator,
    path: &str,
    body: &str,
) -> String {
    let asked = json!({"method": "POST", "path": path, "body": body});
    let options = post(addr, "/auth/challenge", &asked);
    assert_eq!(status(&options), "200", "{options}");
    authenticator.get(&json_body(&options), &origin(addr))
}

fn refused(answer: &str, why: &str) {
    assert_eq!(status(answer), "401", "{answer}");
    let error = json_body(answer);
    assert_eq!(error["ok"], false);
    assert!(error["error"].as_str().unwrap().contains(why), "{error}");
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

#[test]
fn a_code_enrols_once_and_not_when_wrong_or_expired() {
    let (world, _phone) = enrolled("codes");
    let mac = Authenticator::new(8);
    let dead = |answer: &str| refused(answer, "not valid, or it has expired");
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
fn a_write_runs_only_with_an_assertion_over_that_write() {
    let (world, phone) = enrolled("write");
    let body = r#"{"text": "héllo"}"#;

    refused(
        &request(world.addr, "POST", TEST_WRITE, body, None),
        "needs your passkey",
    );
    refused(
        &request(world.addr, "POST", TEST_WRITE, body, Some("not base64!")),
        "could not be read",
    );
    refused(
        &request(
            world.addr,
            "POST",
            TEST_WRITE,
            body,
            Some(&STANDARD.encode("{}")),
        ),
        "could not be read",
    );

    let assertion = sign(world.addr, &phone, TEST_WRITE, body);
    let answer = request(world.addr, "POST", TEST_WRITE, body, Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");
    assert_eq!(json_body(&answer), json!({"ok": true, "by": "phone"}));
    let used = world.store.owner_credentials().unwrap().remove(0);
    assert_eq!(used.last_used_at, Some(world.store.now()));

    // Replayed: the challenge was consumed.
    refused(
        &request(world.addr, "POST", TEST_WRITE, body, Some(&assertion)),
        "expired or was used",
    );
}

#[test]
fn an_assertion_for_another_request_or_an_expired_one_is_refused() {
    let (world, phone) = enrolled("mismatch");
    let body = r#"{"option": "A"}"#;
    let other = "is for another request";

    let assertion = sign(world.addr, &phone, TEST_WRITE, body);
    let changed = r#"{"option": "B"}"#;
    refused(
        &request(world.addr, "POST", TEST_WRITE, changed, Some(&assertion)),
        other,
    );
    let elsewhere = "/api/actions/pause";
    refused(
        &request(world.addr, "POST", elsewhere, body, Some(&assertion)),
        other,
    );
    let query = format!("{TEST_WRITE}?x=1");
    refused(
        &request(world.addr, "POST", &query, body, Some(&assertion)),
        other,
    );
    refused(
        &request(world.addr, "PUT", TEST_WRITE, body, Some(&assertion)),
        other,
    );
    // None of those used the challenge up.
    let answer = request(world.addr, "POST", TEST_WRITE, body, Some(&assertion));
    assert_eq!(status(&answer), "200", "{answer}");

    let late = sign(world.addr, &phone, TEST_WRITE, body);
    world.clock.advance(CHALLENGE_LIFE);
    refused(
        &request(world.addr, "POST", TEST_WRITE, body, Some(&late)),
        "expired or was used",
    );
}

#[test]
fn an_assertion_that_does_not_verify_is_refused() {
    let (world, mut phone) = enrolled("verify");
    let body = "{}";
    let wrong = "did not verify";
    let ask = || {
        let asked = json!({"method": "POST", "path": TEST_WRITE, "body": body});
        json_body(&post(world.addr, "/auth/challenge", &asked))
    };
    let write = |assertion: &str| request(world.addr, "POST", TEST_WRITE, body, Some(assertion));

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
    // Both challenges are issued while the stored counter is 0.
    let ask = || {
        let asked = json!({"method": "POST", "path": TEST_WRITE, "body": "{}"});
        json_body(&post(world.addr, "/auth/challenge", &asked))
    };
    let (first, second) = (ask(), ask());
    let write = |assertion: &str| request(world.addr, "POST", TEST_WRITE, "{}", Some(assertion));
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
    let asked = json!({"method": "POST", "path": TEST_WRITE, "body": "{}"});
    let assertions: Vec<String> = (1..=6)
        .map(|counter| {
            phone.counter = counter;
            let options = json_body(&post(world.addr, "/auth/challenge", &asked));
            phone.get(&options, &origin(world.addr))
        })
        .collect();
    let addr = world.addr;
    let answers: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = assertions
            .iter()
            .map(|a| scope.spawn(move || request(addr, "POST", TEST_WRITE, "{}", Some(a))))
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
fn two_submissions_of_one_assertion_at_once_run_the_write_once() {
    let (world, phone) = enrolled("race-write");
    let assertion = sign(world.addr, &phone, TEST_WRITE, "{}");
    let (addr, assertion) = (world.addr, assertion.as_str());
    let answers: Vec<String> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..4)
            .map(|_| scope.spawn(move || request(addr, "POST", TEST_WRITE, "{}", Some(assertion))))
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
fn a_revoked_passkey_writes_nothing_and_no_passkey_gets_no_challenge() {
    let (world, phone) = enrolled("revoke");
    let assertion = sign(world.addr, &phone, TEST_WRITE, "{}");
    let id = world.store.owner_credentials().unwrap()[0].id;
    assert!(world.store.revoke_owner_credential(id, "admin").unwrap());
    refused(
        &request(world.addr, "POST", TEST_WRITE, "{}", Some(&assertion)),
        "revoked",
    );
    let asked = json!({"method": "POST", "path": TEST_WRITE, "body": "{}"});
    let answer = post(world.addr, "/auth/challenge", &asked);
    assert_eq!(status(&answer), "409", "{answer}");
}

#[test]
fn every_method_but_get_and_head_under_api_needs_an_assertion() {
    let (world, phone) = enrolled("methods");
    for method in ["POST", "PUT", "PATCH", "DELETE", "OPTIONS", "post"] {
        for path in [
            TEST_WRITE,
            "/api/system",
            "/api/topics/1/reply",
            "/api/nothing",
        ] {
            let answer = request(world.addr, method, path, "{}", None);
            assert_eq!(status(&answer), "401", "{method} {path}: {answer}");
            assert_eq!(header(&answer, "cache-control"), Some("no-store"));
        }
    }
    // Nothing about the target is looked at first: `..` is 400 only once
    // the assertion is good.
    let dots = "/api/actions/pause?note=..";
    assert_eq!(
        status(&request(world.addr, "POST", dots, "{}", None)),
        "401"
    );
    let signed = sign(world.addr, &phone, dots, "{}");
    assert_eq!(
        status(&request(world.addr, "POST", dots, "{}", Some(&signed))),
        "400"
    );
    // Reads need none, and neither does anything outside /api/.
    assert_eq!(status(&get(world.addr, "/api/system")), "200");
    assert_eq!(
        status(&send(world.addr, b"HEAD /api/tickets HTTP/1.1\r\n\r\n")),
        "200"
    );
    assert_eq!(status(&request(world.addr, "POST", "/", "{}", None)), "405");
    // Past the guard, a path with no write route is still not one.
    let assertion = sign(world.addr, &phone, "/api/system", "{}");
    let answer = request(world.addr, "POST", "/api/system", "{}", Some(&assertion));
    assert_eq!(status(&answer), "405", "{answer}");
}

#[test]
fn the_auth_routes_take_json_posts_only_and_cap_waiting_challenges() {
    let (world, _phone) = enrolled("auth");
    let asked = json!({"method": "POST", "path": TEST_WRITE, "body": "{}"}).to_string();
    let get_it = get(world.addr, "/auth/challenge");
    assert_eq!(status(&get_it), "405");
    assert_eq!(header(&get_it, "allow"), Some("POST"));
    assert_eq!(status(&get(world.addr, "/auth/nothing")), "404");
    let form = format!(
        "POST /auth/challenge HTTP/1.1\r\nOrigin: {}\r\nContent-Type: text/plain\r\n\
         Content-Length: {}\r\n\r\n{asked}",
        origin(world.addr),
        asked.len()
    );
    assert_eq!(status(&send(world.addr, form.as_bytes())), "415");
    assert_eq!(
        status(&request(
            world.addr,
            "POST",
            "/auth/challenge",
            "nonsense",
            None
        )),
        "400"
    );
    let partial = json!({"method": "POST", "path": TEST_WRITE});
    assert_eq!(
        status(&post(world.addr, "/auth/challenge", &partial)),
        "400"
    );
    assert_eq!(
        status(&post(world.addr, "/auth/enrol", &json!({"code": "x"}))),
        "400"
    );

    for _ in 0..crate::store::MAX_CHALLENGES {
        let answer = request(world.addr, "POST", "/auth/challenge", &asked, None);
        assert_eq!(status(&answer), "200");
        assert_eq!(header(&answer, "cache-control"), Some("no-store"));
    }
    assert_eq!(
        status(&request(
            world.addr,
            "POST",
            "/auth/challenge",
            &asked,
            None
        )),
        "503"
    );
    world.clock.advance(CHALLENGE_LIFE);
    assert_eq!(
        status(&request(
            world.addr,
            "POST",
            "/auth/challenge",
            &asked,
            None
        )),
        "200"
    );
}

#[test]
fn a_console_with_no_relying_party_takes_no_writes_and_enrols_nothing() {
    let world = world("no-rp", Duration::from_secs(5));
    refused(
        &request(world.addr, "POST", TEST_WRITE, "{}", None),
        "no passkey set up",
    );
    code(&world, "code", "phone");
    let answer = post(world.addr, "/auth/enrol/options", &json!({"code": "code"}));
    assert_eq!(status(&answer), "404", "{answer}");
}

#[test]
fn the_relying_party_needs_a_secure_origin_that_matches_its_id() {
    let console = |rp_id: Option<&str>, origin: Option<&str>| crate::config::Console {
        listen: "127.0.0.1:1".parse().unwrap(),
        rp_id: rp_id.map(str::to_string),
        origin: origin.map(str::to_string),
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
}
