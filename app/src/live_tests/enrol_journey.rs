//! A real app-client journey from enrolment to removal of a device.

use super::{Live, built, run};
use crate::client::{Fetch, Http, ReadError, auth, nav, settings, system};
use crate::platform::{Passkey, PasskeyError};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use ring::digest::{SHA256, digest};
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};

// The same WebAuthn software authenticator as yard's console passkey tests: a throwaway
// ES256 key, no attestation, and a counter of zero (authenticators may not keep one).
struct SoftwareKey {
    key: EcdsaKeyPair,
    rng: SystemRandom,
    origin: String,
    id: u8,
}

impl SoftwareKey {
    fn new(origin: String, id: u8) -> Self {
        let rng = SystemRandom::new();
        let bytes = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, bytes.as_ref(), &rng)
            .unwrap();
        Self {
            key,
            rng,
            origin,
            id,
        }
    }

    fn client(&self, kind: &str, options: &Value) -> Vec<u8> {
        json!({"type": kind, "challenge": options["challenge"], "origin": self.origin, "crossOrigin": false}).to_string().into_bytes()
    }

    fn data(&self, options: &Value, create: bool) -> Vec<u8> {
        let rp = if create {
            &options["rp"]["id"]
        } else {
            &options["rpId"]
        }
        .as_str()
        .unwrap();
        let mut data = digest(&SHA256, rp.as_bytes()).as_ref().to_vec();
        data.push(if create { 0x45 } else { 0x05 });
        data.extend_from_slice(&[0; 4]);
        if create {
            let point = self.key.public_key().as_ref();
            data.extend_from_slice(&[0; 16]);
            data.extend_from_slice(&16_u16.to_be_bytes());
            data.extend_from_slice(&[self.id; 16]);
            data.extend_from_slice(&[0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20]);
            data.extend_from_slice(&point[1..33]);
            data.extend_from_slice(&[0x22, 0x58, 0x20]);
            data.extend_from_slice(&point[33..65]);
        }
        data
    }
}

impl Passkey for SoftwareKey {
    fn create(&self, options: &Value) -> Result<Value, PasskeyError> {
        let data = self.data(options, true);
        let mut attestation = b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x58".to_vec();
        attestation.push(u8::try_from(data.len()).unwrap());
        attestation.extend_from_slice(&data);
        let id = URL_SAFE_NO_PAD.encode([self.id; 16]);
        Ok(
            json!({"id": id, "rawId": id, "type": "public-key", "authenticatorAttachment": "platform", "clientExtensionResults": {"credProps": {"rk": true}}, "response": {"clientDataJSON": URL_SAFE_NO_PAD.encode(self.client("webauthn.create", options)), "attestationObject": URL_SAFE_NO_PAD.encode(attestation), "authenticatorData": URL_SAFE_NO_PAD.encode(data), "publicKeyAlgorithm": -7, "transports": ["internal", "hybrid"]}}),
        )
    }

    fn get(&self, options: &Value) -> Result<Value, PasskeyError> {
        let data = self.data(options, false);
        let client = self.client("webauthn.get", options);
        let mut signed = data.clone();
        signed.extend_from_slice(digest(&SHA256, &client).as_ref());
        let signature = self.key.sign(&self.rng, &signed).unwrap();
        let id = URL_SAFE_NO_PAD.encode([self.id; 16]);
        Ok(
            json!({"id": id, "rawId": id, "type": "public-key", "authenticatorAttachment": "platform", "clientExtensionResults": {}, "response": {"clientDataJSON": URL_SAFE_NO_PAD.encode(client), "authenticatorData": URL_SAFE_NO_PAD.encode(data), "signature": URL_SAFE_NO_PAD.encode(signature.as_ref()), "userHandle": null}}),
        )
    }
}

#[test]
fn enrolled_device_signs_in_and_removal_refuses_its_session_and_passkey() {
    built();
    let started = std::time::Instant::now();
    let live = Live::start("enrol journey");
    // The daemon's WebAuthn relying party is localhost, not its loopback IP address.
    let origin = live.origin.replace("127.0.0.1", "localhost");
    // The live harness seeds a placeholder credential, not a usable WebAuthn key.
    run(&built().yard, |c| {
        c.arg("--config")
            .arg(live.dir.join("yard.toml"))
            .args(["owner", "revoke", "1"])
    });
    let keeper = SoftwareKey::new(origin.clone(), 41);
    let keeper_app = Http::new();
    let keeper_code = run(&built().yard, |c| {
        c.arg("--config")
            .arg(live.dir.join("yard.toml"))
            .args(["owner", "enroll", "--label", "keeper"])
    });
    auth::enrol(
        &keeper_app,
        &keeper,
        &origin,
        keeper_code.lines().next().unwrap(),
    )
    .unwrap();
    let keeper_token = auth::sign_in(&keeper_app, &keeper, &origin).unwrap();
    keeper_app.set_token(&origin, Some(keeper_token));
    let device = SoftwareKey::new(origin.clone(), 42);
    let app = Http::new();
    let code = run(&built().yard, |c| {
        c.arg("--config").arg(live.dir.join("yard.toml")).args([
            "owner",
            "enroll",
            "--label",
            "new device",
        ])
    });
    auth::enrol(&app, &device, &origin, code.lines().next().unwrap()).unwrap();
    let token = auth::sign_in(&app, &device, &origin).unwrap();
    app.set_token(&origin, Some(token));
    nav::get(&app, &origin).expect("the newly signed-in device can read the page");

    let keys = system::get(&keeper_app, &origin).unwrap().passkeys;
    let key = keys
        .iter()
        .find(|k| k.label == "new device")
        .expect("the device is listed");
    settings::remove(&keeper_app, &origin, key.id).unwrap();
    assert_eq!(
        nav::get(&app, &origin).unwrap_err(),
        ReadError::SignIn,
        "the removed device's old session must be refused"
    );
    assert_eq!(
        auth::sign_in(&app, &device, &origin),
        Err(auth::Failed::Refused(
            "the passkey assertion did not verify".into()
        )),
        "the removed passkey must not sign in again"
    );
    eprintln!("enrol journey, excluding build: {:?}", started.elapsed());
}
