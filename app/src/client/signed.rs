//! A signed write (console-api.md, Each signed write): a one-use challenge for the exact
//! request, an assertion over it when `[console] signed_writes` is on, and the write sent with
//! the one or the other in its header. A keep-list answer, a confirm and each action button are
//! signed.

use serde_json::Value;

use super::auth;
use super::picture::{WriteError, Written, read_reply};
use super::{Answer, Fetch, Method, NoAnswer};
use crate::platform::Passkey;

/// The refusals that mean "sign this one": the write needs a challenge, or an assertion.
fn wants_signing(answer: &Answer) -> bool {
    answer.status == 401
        && serde_json::from_str::<Value>(&answer.body).is_ok_and(|v| {
            matches!(
                v["error"].as_str(),
                Some("challenge_required" | "assertion_required")
            )
        })
}

/// `POST <origin><path>` with `body`, signed: the one-use header comes from [`auth::one_use`],
/// which asks the challenge for `path` (the request target, query included) and `body` as sent,
/// and has the device's passkey sign it when the console asks for an assertion.
pub(crate) fn write(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    path: &str,
    body: &[u8],
) -> Result<Written, WriteError> {
    write_answer(fetch, passkey, origin, path, body).and_then(read_reply)
}

/// Send a signed write with fresh challenges after explicit update refusals, leaving
/// endpoint-specific replies (such as a request to confirm) for the caller to interpret.
pub(super) fn write_answer(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    path: &str,
    body: &[u8],
) -> Result<Answer, WriteError> {
    let mut attempt = 0;
    loop {
        let (name, value) =
            auth::one_use(fetch, passkey, origin, path, &String::from_utf8_lossy(body))?;
        let answer = fetch
            .send_with(
                Method::Json,
                &format!("{origin}{path}"),
                body,
                &[(name, &value)],
            )
            .map_err(|NoAnswer| WriteError::NoAnswer)?;
        if !super::updating::refused(&answer) || !fetch.wait_updating(attempt) {
            return Ok(answer);
        }
        attempt = attempt.saturating_add(1);
    }
}

/// As [`write`] for a write that is signed only sometimes (an answer, when its question holds a
/// keep-list item): it goes out as a session write, and when the console says it needs signing
/// it is signed and sent again. A refused write consumed nothing.
pub(crate) fn write_if_asked(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    path: &str,
    body: &[u8],
) -> Result<Written, WriteError> {
    let answer = fetch
        .send(Method::Json, &format!("{origin}{path}"), body)
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    if wants_signing(&answer) {
        return write(fetch, passkey, origin, path, body);
    }
    read_reply(answer)
}

#[cfg(test)]
mod tests {
    use base64::Engine;
    use base64::engine::general_purpose::STANDARD;
    use serde_json::json;

    use super::*;
    use crate::fixtures::{Fake, Passkeys};

    const ORIGIN: &str = "https://y";

    #[test]
    fn the_challenge_is_asked_for_the_exact_request_and_its_id_goes_with_the_write() {
        let fake = Fake::console();
        let passkey = Passkeys::signing();
        write(
            &fake,
            &passkey,
            ORIGIN,
            "/api/decisions/D-1-1/confirm",
            b"{}",
        )
        .unwrap();
        let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(
            asked,
            json!({"method": "POST", "path": "/api/decisions/D-1-1/confirm", "body": "{}"})
        );
        assert_eq!(
            fake.headers(),
            [(
                "https://y/api/decisions/D-1-1/confirm".to_owned(),
                "X-Yard-Challenge: c-1".to_owned()
            )]
        );
        let written = fake.written();
        assert_eq!(written.len(), 1);
        assert_eq!(written[0].2, b"{}", "the body signed is the body sent");
        assert!(passkey.asked().is_empty(), "no assertion is asked for");
    }

    /// The device's passkey (`State.passkey`, the one sign-in uses) signs the challenge, and
    /// the credential it gives goes with the write as `X-Yard-Assertion`.
    #[test]
    fn with_signed_writes_on_the_devices_passkey_signs_the_challenge_and_its_assertion_goes_with_the_write()
     {
        let fake = Fake::console();
        fake.answer_challenges(
            200,
            r#"{"id":"c-9","assertion":true,"publicKey":{"challenge":"abc"}}"#,
        );
        let passkey = Passkeys::signing();
        write(
            &fake,
            &passkey,
            ORIGIN,
            "/api/decisions/D-1-1/confirm",
            b"{}",
        )
        .unwrap();
        assert_eq!(passkey.asked(), ["abc"]);
        let (_, header) = &fake.headers()[0];
        let sent = header.strip_prefix("X-Yard-Assertion: ").expect(header);
        let credential: Value = serde_json::from_slice(&STANDARD.decode(sent).unwrap()).unwrap();
        assert_eq!(credential["for"], "abc");
        // The owner closes the prompt: the write is not sent.
        let fake = Fake::console();
        fake.answer_challenges(
            200,
            r#"{"id":"c-9","assertion":true,"publicKey":{"challenge":"abc"}}"#,
        );
        let err = write(
            &fake,
            &Passkeys::cancelling(),
            ORIGIN,
            "/api/decisions/D-1-1/confirm",
            b"{}",
        )
        .unwrap_err();
        assert!(matches!(err, WriteError::Refused(_)), "{err:?}");
        assert!(fake.written().is_empty());
    }

    #[test]
    fn a_session_that_ended_or_no_passkey_stops_the_write_before_it_is_sent() {
        let fake = Fake::console();
        let passkey = Passkeys::signing();
        fake.answer_challenges(401, r#"{"ok":false,"error":"sign_in","detail":"sign in"}"#);
        assert_eq!(
            write(&fake, &passkey, ORIGIN, "/api/x", b"{}"),
            Err(WriteError::SignIn)
        );
        fake.answer_challenges(409, r#"{"ok":false,"error":"no passkey is registered"}"#);
        assert_eq!(
            write(&fake, &passkey, ORIGIN, "/api/x", b"{}"),
            Err(WriteError::Refused("no passkey is registered".into()))
        );
        assert!(fake.written().is_empty());
    }

    #[test]
    fn a_write_the_console_does_not_ask_signed_goes_once_and_one_it_does_is_signed_then_sent() {
        let fake = Fake::console();
        let passkey = Passkeys::signing();
        write_if_asked(
            &fake,
            &passkey,
            ORIGIN,
            "/api/questions/5/answer",
            b"{\"option\":\"A\"}",
        )
        .unwrap();
        assert!(fake.challenges().is_empty());
        assert_eq!(fake.written().len(), 1);

        let fake = Fake::console();
        fake.require_signing("/api/questions/5/answer");
        write_if_asked(
            &fake,
            &passkey,
            ORIGIN,
            "/api/questions/5/answer",
            b"{\"option\":\"A\"}",
        )
        .unwrap();
        assert_eq!(
            fake.written().len(),
            2,
            "the plain try, then the signed write"
        );
        assert_eq!(fake.challenges().len(), 1);
        assert_eq!(fake.headers()[0].1, "X-Yard-Challenge: c-1");
        let asked: Value = serde_json::from_str(&fake.challenges()[0]).unwrap();
        assert_eq!(asked["body"], "{\"option\":\"A\"}");
    }

    #[test]
    fn a_signed_write_refused_for_its_assertion_is_not_a_sign_in() {
        let fake = Fake::console();
        fake.answer_writes(
            401,
            r#"{"ok":false,"error":"assertion_required","detail":"the assertion did not verify"}"#,
        );
        assert_eq!(
            write(&fake, &Passkeys::signing(), ORIGIN, "/api/x", b"{}"),
            Err(WriteError::Refused("the assertion did not verify".into()))
        );
    }
}
