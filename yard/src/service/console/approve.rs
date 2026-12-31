//! An app signing in by the owner approving it in their own browser
//! (`docs/design/identities.md`, section 4; the routes are in
//! `docs/design/console-api.md`, Approve an app). The app starts a request,
//! the page approves it with a passkey and gets a one-time code, and the app
//! trades that code and its verifier for a session. None needs a session.
//!
//! Edit it for: the `/auth/approve*` and `/auth/collect` routes.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use webauthn_rs::prelude::{PublicKeyCredential, Webauthn};

use super::Console;
use super::passkey::{bad, new_session_value};
use super::writes::Refusal;
use crate::service::owner::sha256_hex;
use crate::store::AppStarted;
use crate::types::Timestamp;

/// How long a request waits, from its start, for approval and collection.
const REQUEST_LIFE: Duration = Duration::from_secs(5 * 60);

/// How long the one-time code is good, the request's end permitting.
const CODE_LIFE: Duration = Duration::from_secs(60);

/// The most bytes an app's name may have.
const MAX_NAME: usize = 64;

const OVER: &str = "this request has run out or was already approved";
const NOT_COLLECTED: &str = "that code is not valid, or it has expired";

/// The 32 bytes `body[field]` holds in base64url with no padding.
fn bytes32<'a>(body: &'a Value, field: &str) -> Result<(&'a str, Vec<u8>), Refusal> {
    let text = body[field].as_str().ok_or_else(|| bad(field))?;
    match URL_SAFE_NO_PAD.decode(text) {
        Ok(bytes) if bytes.len() == 32 => Ok((text, bytes)),
        _ => Err(bad(field)),
    }
}

/// The app's challenge and name, as every approval route but collect takes
/// them.
fn request_of(body: &Value) -> Result<(&str, &str), Refusal> {
    let (challenge, _) = bytes32(body, "challenge")?;
    let name = body["name"]
        .as_str()
        .filter(|name| (1..=MAX_NAME).contains(&name.len()))
        .ok_or_else(|| bad("name"))?;
    Ok((challenge, name))
}

/// What a passkey challenge for this approval is issued for. No sign-in or
/// write has it: those are issued for `sign-in` or to a session.
fn approval_action(challenge: &str, name: &str) -> String {
    sha256_hex(json!(["approve", challenge, name]).to_string().as_bytes())
}

impl Console {
    /// `{"challenge", "name"}`: keep the app's request.
    pub(super) fn approve_start(&self, body: &Value) -> Result<Value, Refusal> {
        let (challenge, name) = request_of(body)?;
        let expires = Timestamp(self.clock.now().0 + REQUEST_LIFE.as_millis() as i64);
        match self.store()?.start_app_request(challenge, name, expires)? {
            AppStarted::Done => Ok(json!({ "ok": true, "expires_at": expires.0 })),
            AppStarted::Waiting => Err(Refusal::new(409, "that request is already waiting")),
            AppStarted::Over => Err(Refusal::new(410, OVER)),
            AppStarted::Full => Err(Refusal::new(
                503,
                "too many apps are waiting: try again in five minutes",
            )),
        }
    }

    /// `{"challenge", "name"}`: the passkey options that approve a waiting
    /// request.
    pub(super) fn approve_options(
        &self,
        webauthn: &Webauthn,
        body: &Value,
    ) -> Result<Value, Refusal> {
        let (challenge, name) = request_of(body)?;
        if self.store()?.app_request(challenge, name)?.is_none() {
            return Err(Refusal::new(410, OVER));
        }
        self.issue(webauthn, &approval_action(challenge, name), None)
    }

    /// `{"challenge", "name", "credential"}`: check the assertion, end the
    /// request and answer the one-time code. `webauthn` takes only
    /// `[console] origin`.
    pub(super) fn approve(&self, webauthn: &Webauthn, body: &Value) -> Result<Value, Refusal> {
        let (challenge, name) = request_of(body)?;
        let assertion: PublicKeyCredential =
            serde_json::from_value(body["credential"].clone()).map_err(|_| bad("credential"))?;
        let store = self.store()?;
        if store.app_request(challenge, name)?.is_none() {
            return Err(Refusal::new(410, OVER));
        }
        let refuse = |detail: &str| Refusal::new(401, detail);
        let action = approval_action(challenge, name);
        let signature = self.verify(&store, webauthn, &assertion, &action, None, refuse)?;
        let code = new_session_value()?;
        let expires = store.atomically(|| {
            signature.consume(&store, refuse)?;
            store
                .approve_app_request(
                    challenge,
                    name,
                    &sha256_hex(code.as_bytes()),
                    signature.credential.id,
                    CODE_LIFE.as_millis() as i64,
                )?
                .ok_or_else(|| Refusal::new(410, OVER))
        })?;
        eprintln!(
            "yardd: console passkey: app {name:?} approved with passkey {:?}",
            signature.credential.label
        );
        Ok(json!({ "ok": true, "code": code, "expires_at": expires.0 }))
    }

    /// `{"code", "verifier"}`: trade an approval for a session token. Any
    /// attempt with the code uses it up, one with a malformed verifier too.
    pub(super) fn collect(&self, body: &Value) -> Result<Value, Refusal> {
        let code = body["code"].as_str().ok_or_else(|| bad("code"))?;
        // Refused only after the code is used up.
        let proof = bytes32(body, "verifier")
            .map(|(_, verifier)| URL_SAFE_NO_PAD.encode(digest(&SHA256, &verifier)));
        let token = new_session_value()?;
        let days = i64::from(self.session_days());
        let expires = Timestamp(self.clock.now().0 + days * 86_400_000);
        let store = self.store()?;
        // A refusal is an `Ok` here, so that the code's use commits.
        let made = store.atomically(|| {
            let approval = store.take_app_approval(&sha256_hex(code.as_bytes()))?;
            let matches = |challenge: &String| proof.as_ref().is_ok_and(|p| p == challenge);
            let Some(approval) = approval.filter(|approval| matches(&approval.challenge)) else {
                return Ok::<_, Refusal>(false);
            };
            store.new_session(&sha256_hex(token.as_bytes()), approval.credential, expires)?;
            Ok(true)
        })?;
        proof?;
        match made {
            true => Ok(json!({ "ok": true, "token": token, "expires_at": expires.0 })),
            false => Err(Refusal::new(401, NOT_COLLECTED)),
        }
    }
}
