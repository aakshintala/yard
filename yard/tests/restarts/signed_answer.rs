//! A ticket parked on a question waits for the owner's signed answer
//! (journeys.md line 3), on the pass kit of `pass.rs`. The build asks, and
//! the owner answers on the console with a note that runs the ticket again,
//! signed with their passkey, here a software key. Edit it for: that path,
//! start to finish.

use std::fs;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};
use yard::ports::job_runner::JobKind;

use super::hermetic;
use super::pass::{Held, Model, Pass};

const ORIGIN: &str = "http://localhost";

/// The owner's words; the build's brief must hold them byte for byte.
const WORDS: &str = "Drop the oldest item;  never refuse the fourth one.";

/// The owner's device: a software passkey.
pub(crate) struct Passkey {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    id: [u8; 16],
}

impl Passkey {
    pub(crate) fn new() -> Passkey {
        let rng = SystemRandom::new();
        let alg = &ECDSA_P256_SHA256_ASN1_SIGNING;
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
        Passkey {
            key: EcdsaKeyPair::from_pkcs8(alg, pkcs8.as_ref(), &rng).unwrap(),
            rng,
            id: [7; 16],
        }
    }

    fn client_data(kind: &str, options: &Value) -> Vec<u8> {
        let challenge = &options["publicKey"]["challenge"];
        json!({"type": kind, "challenge": challenge, "origin": ORIGIN, "crossOrigin": false})
            .to_string()
            .into_bytes()
    }

    /// The authenticator data: the relying party's hash, the flags (user
    /// present and verified) and a zero counter.
    fn data(rp: &Value, flags: u8) -> Vec<u8> {
        let mut data = digest(&SHA256, rp.as_str().unwrap().as_bytes())
            .as_ref()
            .to_vec();
        data.push(0x05 | flags);
        data.extend_from_slice(&[0; 4]);
        data
    }

    fn credential(&self, response: Value) -> Value {
        let id = URL_SAFE_NO_PAD.encode(self.id);
        json!({"id": id, "rawId": id, "type": "public-key",
               "clientExtensionResults": {}, "response": response})
    }

    /// A new credential, with no attestation.
    pub(crate) fn create(&self, options: &Value) -> Value {
        let point = self.key.public_key().as_ref();
        // 0x40: attested credential data follows.
        let mut data = Self::data(&options["publicKey"]["rp"]["id"], 0x40);
        data.extend_from_slice(&[0; 16]);
        data.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
        data.extend_from_slice(&self.id);
        // CBOR: {1: 2, 3: -7, -1: 1, -2: x, -3: y}, an ES256 key.
        data.extend_from_slice(&[0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20]);
        data.extend_from_slice(&point[1..33]);
        data.extend_from_slice(&[0x22, 0x58, 0x20]);
        data.extend_from_slice(&point[33..65]);
        // CBOR: {"fmt": "none", "attStmt": {}, "authData": <bytes>}.
        let mut object = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
        object.push(u8::try_from(data.len()).unwrap());
        object.extend_from_slice(&data);
        let client = Self::client_data("webauthn.create", options);
        self.credential(json!({
            "clientDataJSON": URL_SAFE_NO_PAD.encode(client),
            "attestationObject": URL_SAFE_NO_PAD.encode(object),
        }))
    }

    pub(crate) fn assert(&self, options: &Value) -> Value {
        let data = Self::data(&options["publicKey"]["rpId"], 0);
        let client = Self::client_data("webauthn.get", options);
        let mut signed = data.clone();
        signed.extend_from_slice(digest(&SHA256, &client).as_ref());
        let signature = self.key.sign(&self.rng, &signed).unwrap();
        self.credential(json!({
            "clientDataJSON": URL_SAFE_NO_PAD.encode(client),
            "authenticatorData": URL_SAFE_NO_PAD.encode(data),
            "signature": URL_SAFE_NO_PAD.encode(signature.as_ref()),
            "userHandle": null,
        }))
    }
}

/// What the console page sends: a POST with the session cookie and the
/// assertion header when given. The status, the cookie set and the body.
pub(crate) fn post(
    base: &str,
    session: &str,
    path: &str,
    body: &str,
    assertion: Option<&Value>,
) -> (u16, String, Value) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent
        .post(format!("{base}{path}"))
        .header("Origin", ORIGIN)
        .header("Content-Type", "application/json")
        .header("Cookie", format!("yard_session={session}"));
    if let Some(assertion) = assertion {
        let header = STANDARD.encode(assertion.to_string());
        request = request.header("X-Yard-Assertion", header);
    }
    let mut answer = request.send(body).unwrap();
    let cookie = answer
        .headers()
        .get("set-cookie")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("yard_session="))
        .and_then(|value| value.split(';').next())
        .unwrap_or_default()
        .to_string();
    let status = answer.status().as_u16();
    let body = answer.body_mut().read_json().unwrap_or(Value::Null);
    (status, cookie, body)
}

/// The real `yard` command.
fn yard(pass: &Pass, args: &[&str]) -> String {
    let root = pass.rig.yard.root.path();
    let out = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .env("YARD_CONFIG", root.join("yard.toml"))
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "yard {args:?}: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

/// The briefs the builds were given.
fn briefs(pass: &Pass) -> Vec<String> {
    fs::read_dir(pass.go.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_name().to_string_lossy().starts_with("prompt."))
        .map(|entry| fs::read_to_string(entry.path()).unwrap())
        .filter(|brief| brief.contains("\n# Build a ticket"))
        .collect()
}

#[test]
fn a_parked_question_waits_for_the_signed_answer_and_the_build_gets_its_words() {
    let mut pass = Pass::new(
        "signed-answer",
        Held::Build,
        Model {
            build_asks: true,
            ..Model::default()
        },
    );
    pass.rig.yard.console =
        format!("origin = {ORIGIN:?}\nrp_id = \"localhost\"\nsigned_writes = true\n");
    pass.rig.yard.edit_config(|text| text);
    pass.rig.with_url();
    pass.start();
    let base = format!("http://{}", pass.rig.yard.listen());

    // The owner enrols a passkey with a code and signs in.
    let out = yard(&pass, &["owner", "enroll", "--label", "phone"]);
    let code = out.lines().next().unwrap().trim();
    let phone = Passkey::new();
    let body = json!({ "code": code }).to_string();
    let (status, _, options) = post(&base, "", "/auth/enrol/options", &body, None);
    assert_eq!(status, 200, "{options}");
    let body = json!({"code": code, "credential": phone.create(&options)}).to_string();
    let (status, _, answer) = post(&base, "", "/auth/enrol", &body, None);
    assert_eq!(status, 200, "{answer}");
    let (_, _, options) = post(&base, "", "/auth/login/options", "{}", None);
    let body = json!({"credential": phone.assert(&options)}).to_string();
    let (status, session, answer) = post(&base, "", "/auth/login", &body, None);
    assert_eq!(status, 200, "{answer}");

    let ticket = pass.ticket();
    assert_eq!(pass.settle(ticket), "parked", "{}", pass.report(ticket));
    assert_eq!(pass.jobs(ticket, JobKind::Build).len(), 1);
    let jobs = pass.rig.jobs_of(ticket).len();
    assert_eq!(briefs(&pass).len(), 1);

    // The owner's session alone, then another key's signature.
    let path = format!("/api/tickets/{ticket}/unpark");
    let note = json!({ "note": WORDS }).to_string();
    let (status, _, refused) = post(&base, &session, &path, &note, None);
    assert_eq!(
        (status, refused["error"].as_str()),
        (401, Some("assertion_required")),
        "{refused}"
    );
    let challenge = json!({"method": "POST", "path": path, "body": note}).to_string();
    let (status, _, options) = post(&base, &session, "/auth/challenge", &challenge, None);
    assert_eq!(status, 200, "{options}");
    let forged = Passkey::new().assert(&options);
    let (status, _, refused) = post(&base, &session, &path, &note, Some(&forged));
    assert_eq!(status, 401, "{refused}");

    // A ticket filed now is picked, built and parks too: yardd has
    // dispatched since the refusals, and still gave the first ticket no job.
    fs::remove_file(pass.go.with_file_name("build-asked")).unwrap();
    let later = pass.ticket();
    assert_eq!(pass.settle(later), "parked", "{}", pass.report(later));
    assert_eq!(pass.standing(ticket).as_deref(), Some("parked"));
    assert_eq!(
        pass.rig.jobs_of(ticket).len(),
        jobs,
        "{}",
        pass.report(ticket)
    );

    // The owner's signed answer: the ticket goes on, to a build whose brief
    // holds their words.
    let (status, _, options) = post(&base, &session, "/auth/challenge", &challenge, None);
    assert_eq!(status, 200, "{options}");
    let signed = phone.assert(&options);
    let (status, _, answered) = post(&base, &session, &path, &note, Some(&signed));
    assert_eq!(status, 200, "{answered}");
    pass.held(ticket, JobKind::Build);
    assert_eq!(
        pass.rig.jobs_of(ticket).len(),
        jobs + 1,
        "{}",
        pass.report(ticket)
    );
    pass.wait("the build's brief to hold the owner's words", || {
        briefs(&pass).iter().any(|brief| brief.contains(WORDS))
    });
}
