//! The owner's passkey on the console (`docs/design/identities.md`, section
//! 4): enrolment with a one-time code, a challenge for each write, and the
//! guard that lets a write run only with an assertion over that write.
//!
//! The routes here are under `/auth/`, outside `/api/`, so asking for a
//! challenge needs no assertion. The WebAuthn checks are the library's:
//! signature, origin, relying party, user verification and the counter.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use webauthn_rs::prelude::{
    Passkey, PasskeyAuthentication, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential, Url, Uuid, Webauthn, WebauthnBuilder,
};

use super::{Answer, Console};
use crate::config;
use crate::service::owner::{code_hash, sha256_hex};
use crate::store::{Consumed, OwnerCredential, Store, StoreError};
use crate::types::Timestamp;

/// The request header that carries a write's assertion: the browser's
/// `PublicKeyCredential` as JSON, in standard base64.
pub const ASSERTION_HEADER: &str = "x-yard-assertion";

/// How long a challenge waits for its assertion.
pub const CHALLENGE_LIFE: Duration = Duration::from_secs(120);

/// The WebAuthn user handle of the one owner. It names nobody.
const OWNER: Uuid = Uuid::from_u128(0x7961_7264_6f77_6e65_7200_0000_0000_0001);

/// Why a request was refused, as the app shows it.
pub struct Refusal {
    status: u16,
    error: String,
}

impl Refusal {
    fn new(status: u16, error: impl Into<String>) -> Refusal {
        Refusal {
            status,
            error: error.into(),
        }
    }

    pub fn answer(&self) -> Answer {
        Answer::json(self.status, &json!({ "ok": false, "error": self.error }))
    }
}

impl From<StoreError> for Refusal {
    fn from(error: StoreError) -> Refusal {
        eprintln!("yardd: console passkey: {error}");
        Refusal::new(500, "Internal Server Error")
    }
}

impl From<serde_json::Error> for Refusal {
    fn from(error: serde_json::Error) -> Refusal {
        Refusal::from(StoreError::Json(error))
    }
}

/// The relying party the config names: `None` when it names none. `origin`
/// must be `https`, or `http` on `localhost`, the two places a browser offers
/// WebAuthn, and `rp_id` must be its host or a parent domain of it.
pub fn relying_party(console: &config::Console) -> Result<Option<Webauthn>, String> {
    let (rp_id, origin) = match (&console.rp_id, &console.origin) {
        (None, None) => return Ok(None),
        (Some(rp_id), Some(origin)) => (rp_id, origin),
        _ => return Err("[console] rp_id and origin go together: set both or neither".into()),
    };
    let url = Url::parse(origin).map_err(|error| format!("[console] origin {origin}: {error}"))?;
    let secure =
        url.scheme() == "https" || (url.scheme() == "http" && url.host_str() == Some("localhost"));
    if !secure {
        return Err(format!(
            "[console] origin {origin} is not a secure context: \
             use https, or http://localhost"
        ));
    }
    WebauthnBuilder::new(rp_id, &url)
        .and_then(|builder| builder.rp_name("Yard").build())
        .map(Some)
        .map_err(|_| {
            format!("[console] rp_id {rp_id} is not the host of origin {origin} or a parent of it")
        })
}

/// SHA-256, as hex, of the request an assertion is for: its method, its
/// target and its body, byte for byte.
pub fn action_hash(method: &str, target: &str, body: &[u8]) -> String {
    let mut action = format!("{method}\n{target}\n").into_bytes();
    action.extend_from_slice(body);
    sha256_hex(&action)
}

fn base64url(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn is_json(content_type: Option<&str>) -> bool {
    content_type
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
}

impl Console {
    fn webauthn(&self) -> Option<Webauthn> {
        // The service checked the config at start, so an error here is none.
        self.config
            .console
            .as_ref()
            .and_then(|console| relying_party(console).ok().flatten())
    }

    fn store(&self) -> Result<Store, StoreError> {
        Store::open(&self.config.database, self.clock.clone())
    }

    /// Let a write through only with the owner's assertion over exactly this
    /// request: 401 otherwise. The one request that consumes the challenge
    /// passes; a second submission of the same assertion finds it gone.
    /// Returns the passkey that signed.
    pub(super) fn guard(
        &self,
        method: &str,
        target: &str,
        body: &[u8],
        assertion: Option<&str>,
    ) -> Result<OwnerCredential, Refusal> {
        let refuse = |why: &str| Refusal::new(401, why);
        let webauthn = self
            .webauthn()
            .ok_or_else(|| refuse("the console has no passkey set up, so it takes no writes"))?;
        let assertion = assertion.ok_or_else(|| refuse("this needs your passkey"))?;
        let unreadable = || refuse("the passkey assertion could not be read");
        let assertion = STANDARD.decode(assertion).map_err(|_| unreadable())?;
        let assertion: PublicKeyCredential =
            serde_json::from_slice(&assertion).map_err(|_| unreadable())?;
        let client: Value = serde_json::from_slice(&assertion.response.client_data_json)
            .map_err(|_| unreadable())?;
        let challenge = client["challenge"].as_str().ok_or_else(unreadable)?;

        let store = self.store()?;
        let waiting = store
            .challenge(challenge)?
            .ok_or_else(|| refuse("the passkey challenge has expired or was used: try again"))?;
        if waiting.action_hash != action_hash(method, target, body) {
            return Err(refuse("the passkey assertion is for another request"));
        }
        let state: PasskeyAuthentication = serde_json::from_str(&waiting.state)?;
        let result = webauthn
            .finish_passkey_authentication(&assertion, &state)
            .map_err(|error| {
                eprintln!("yardd: console passkey: assertion refused: {error}");
                refuse("the passkey assertion did not verify")
            })?;
        let id = base64url(result.cred_id().as_ref());
        let revoked = || refuse("that passkey is revoked");
        let credential = store
            .owner_credentials()?
            .into_iter()
            .find(|credential| credential.credential_id == id)
            .ok_or_else(revoked)?;
        let mut passkey: Passkey = serde_json::from_str(&credential.passkey)?;
        passkey.update_credential(&result);
        let passkey = serde_json::to_string(&passkey)?;
        // The library compared the counter with the one the challenge was
        // issued with; the store compares it with the one it holds now.
        match store.consume_challenge(challenge, credential.id, &passkey, result.counter())? {
            Consumed::Done => Ok(credential),
            Consumed::Gone => Err(refuse(
                "the passkey challenge has expired or was used: try again",
            )),
            Consumed::Refused => {
                eprintln!(
                    "yardd: console passkey: passkey {} is revoked or its counter did not go up",
                    credential.id
                );
                Err(refuse("the passkey assertion did not verify"))
            }
        }
    }

    /// The `/auth/` routes: `enrol/options`, `enrol` and `challenge`.
    pub(super) fn auth(
        &self,
        method: &str,
        route: &str,
        content_type: Option<&str>,
        body: &[u8],
    ) -> Answer {
        if !matches!(route, "enrol/options" | "enrol" | "challenge") {
            return Answer::error(404, true);
        }
        if method != "POST" {
            let mut answer = Answer::error(405, true);
            answer.allow = Some("POST");
            return answer;
        }
        // A page on another origin cannot send JSON without a preflight,
        // which yardd never grants.
        if !is_json(content_type) {
            return Answer::error(415, true);
        }
        let Some(webauthn) = self.webauthn() else {
            return Refusal::new(
                404,
                "the console has no passkey set up: [console] rp_id and origin are not set",
            )
            .answer();
        };
        let Ok(body) = serde_json::from_slice::<Value>(body) else {
            return Answer::error(400, true);
        };
        let done = match route {
            "enrol/options" => self.enrol_options(&webauthn, &body),
            "enrol" => self.enrol(&webauthn, &body),
            _ => self.challenge(&webauthn, &body),
        };
        match done {
            Ok(value) => Answer::json(200, &value),
            Err(refusal) => refusal.answer(),
        }
    }

    /// `{"code"}`: the options the browser creates the passkey with.
    fn enrol_options(&self, webauthn: &Webauthn, body: &Value) -> Result<Value, Refusal> {
        let dead = || Refusal::new(401, "that code is not valid, or it has expired");
        let hash = code_hash(body["code"].as_str().ok_or_else(|| bad("code"))?);
        let store = self.store()?;
        store.live_enrolment(&hash)?.ok_or_else(dead)?;
        let mut registered = Vec::new();
        for credential in store.owner_credentials()? {
            let passkey: Passkey = serde_json::from_str(&credential.passkey)?;
            registered.push(passkey.cred_id().clone());
        }
        let (options, state) = webauthn
            .start_passkey_registration(OWNER, "owner", "Yard owner", Some(registered))
            .map_err(internal)?;
        store
            .begin_enrolment(&hash, &serde_json::to_string(&state)?)?
            .ok_or_else(dead)?;
        Ok(serde_json::to_value(options)?)
    }

    /// `{"code", "credential"}`: check what the browser made and store its
    /// public key, using up the code.
    fn enrol(&self, webauthn: &Webauthn, body: &Value) -> Result<Value, Refusal> {
        let dead = || Refusal::new(401, "that code is not valid, or it has expired");
        let hash = code_hash(body["code"].as_str().ok_or_else(|| bad("code"))?);
        let created: RegisterPublicKeyCredential =
            serde_json::from_value(body["credential"].clone()).map_err(|_| bad("credential"))?;
        let store = self.store()?;
        let state = store.enrolment_state(&hash)?.ok_or_else(dead)?;
        let state: PasskeyRegistration = serde_json::from_str(&state)?;
        let passkey = webauthn
            .finish_passkey_registration(&created, &state)
            .map_err(|error| {
                eprintln!("yardd: console passkey: registration refused: {error}");
                Refusal::new(400, "the passkey did not verify")
            })?;
        let id = base64url(passkey.cred_id().as_ref());
        if store
            .owner_credentials()?
            .iter()
            .any(|credential| credential.credential_id == id)
        {
            return Err(Refusal::new(409, "that passkey is already registered"));
        }
        // The counter the new credential starts at, as the library keeps it.
        let passkey = serde_json::to_value(&passkey)?;
        let sign_count = passkey["cred"]["counter"]
            .as_u64()
            .and_then(|count| u32::try_from(count).ok())
            .ok_or_else(|| Refusal::new(500, "Internal Server Error"))?;
        let credential = store
            .finish_enrolment(&hash, &id, &passkey.to_string(), sign_count)?
            .ok_or_else(dead)?;
        Ok(json!({
            "ok": true,
            "text": format!("Passkey registered: {}", credential.label),
        }))
    }

    /// `{"method", "path", "body"}`: a challenge for that one write, for
    /// [`CHALLENGE_LIFE`]. `path` is the request target, query included.
    fn challenge(&self, webauthn: &Webauthn, body: &Value) -> Result<Value, Refusal> {
        let text = |name: &str| body[name].as_str().ok_or_else(|| bad(name));
        let action = action_hash(text("method")?, text("path")?, text("body")?.as_bytes());
        let store = self.store()?;
        let mut passkeys = Vec::new();
        for credential in store.owner_credentials()? {
            passkeys.push(serde_json::from_str::<Passkey>(&credential.passkey)?);
        }
        if passkeys.is_empty() {
            return Err(Refusal::new(
                409,
                "no passkey is registered: enrol one with yard owner enroll",
            ));
        }
        let (options, state) = webauthn
            .start_passkey_authentication(&passkeys)
            .map_err(internal)?;
        let challenge = base64url(options.public_key.challenge.as_ref());
        let expires = Timestamp(self.clock.now().0 + CHALLENGE_LIFE.as_millis() as i64);
        let state = serde_json::to_string(&state)?;
        match store.new_challenge(&challenge, &action, &state, expires)? {
            true => Ok(serde_json::to_value(options)?),
            false => Err(Refusal::new(
                503,
                "too many passkey challenges are waiting: try again in two minutes",
            )),
        }
    }
}

fn bad(field: &str) -> Refusal {
    Refusal::new(400, format!("the body needs {field}"))
}

fn internal(error: webauthn_rs::prelude::WebauthnError) -> Refusal {
    eprintln!("yardd: console passkey: {error}");
    Refusal::new(500, "Internal Server Error")
}
