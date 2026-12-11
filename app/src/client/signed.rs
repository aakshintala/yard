//! A signed write (console-api.md, Each signed write): a one-use challenge for the exact
//! request, an assertion over it when `[console] signed_writes` is on, and the write sent with
//! the one or the other in its header. A keep-list answer, a confirm and each action button are
//! signed.

use serde_json::{Value, json};

use super::picture::{WriteError, Written, read_reply};
use super::{Answer, Fetch, Method, NoAnswer};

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

/// `POST <origin><path>` with `body`, signed: the challenge is asked for `path` (the request
/// target, query included) and `body` as sent, so the write's body is the one signed.
pub fn write(
    fetch: &dyn Fetch,
    origin: &str,
    path: &str,
    body: &[u8],
) -> Result<Written, WriteError> {
    let text = String::from_utf8_lossy(body);
    let asked = json!({ "method": "POST", "path": path, "body": text }).to_string();
    let issued = fetch
        .send(
            Method::Json,
            &format!("{origin}/auth/challenge"),
            asked.as_bytes(),
        )
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    let options: Value = match serde_json::from_str(&issued.body) {
        Ok(v) if issued.status == 200 => v,
        _ => {
            // Whatever the console refused with: a session that ended, or no passkey enrolled.
            return Err(match read_reply(issued) {
                Err(e) => e,
                Ok(_) => WriteError::Refused("Yard gave no challenge".into()),
            });
        }
    };
    let header = match options["assertion"].as_bool() {
        Some(false) => (
            "X-Yard-Challenge",
            options["id"].as_str().unwrap_or("").to_owned(),
        ),
        _ => (
            "X-Yard-Assertion",
            fetch
                .assertion(&options["publicKey"])
                .map_err(WriteError::Refused)?,
        ),
    };
    let answer = fetch
        .send_signed(&format!("{origin}{path}"), body, (header.0, &header.1))
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    read_reply(answer)
}

/// As [`write`] for a write that is signed only sometimes (an answer, when its question holds a
/// keep-list item): it goes out as a session write, and when the console says it needs signing
/// it is signed and sent again. A refused write consumed nothing.
pub fn write_if_asked(
    fetch: &dyn Fetch,
    origin: &str,
    path: &str,
    body: &[u8],
) -> Result<Written, WriteError> {
    let answer = fetch
        .send(Method::Json, &format!("{origin}{path}"), body)
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    if wants_signing(&answer) {
        return write(fetch, origin, path, body);
    }
    read_reply(answer)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://y";

    #[test]
    fn the_challenge_is_asked_for_the_exact_request_and_its_id_goes_with_the_write() {
        let fake = Fake::console();
        write(&fake, ORIGIN, "/api/decisions/D-1-1/confirm", b"{}").unwrap();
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
    }

    #[test]
    fn with_signed_writes_on_the_device_signs_the_challenge_and_the_assertion_goes_with_the_write()
    {
        let fake = Fake::console();
        fake.answer_challenges(
            200,
            r#"{"id":"c-9","assertion":true,"publicKey":{"challenge":"abc"}}"#,
        );
        // No passkey call yet (app.md, ticket 3): the write is not sent, and says why.
        let err = write(&fake, ORIGIN, "/api/decisions/D-1-1/confirm", b"{}").unwrap_err();
        assert!(matches!(err, WriteError::Refused(_)), "{err:?}");
        assert!(fake.written().is_empty());
        fake.sign_with("QVNTRVJU");
        write(&fake, ORIGIN, "/api/decisions/D-1-1/confirm", b"{}").unwrap();
        assert_eq!(fake.headers()[0].1, "X-Yard-Assertion: QVNTRVJU");
    }

    #[test]
    fn a_session_that_ended_or_no_passkey_stops_the_write_before_it_is_sent() {
        let fake = Fake::console();
        fake.answer_challenges(401, r#"{"ok":false,"error":"sign_in","detail":"sign in"}"#);
        assert_eq!(
            write(&fake, ORIGIN, "/api/x", b"{}"),
            Err(WriteError::SignIn)
        );
        fake.answer_challenges(409, r#"{"ok":false,"error":"no passkey is registered"}"#);
        assert_eq!(
            write(&fake, ORIGIN, "/api/x", b"{}"),
            Err(WriteError::Refused("no passkey is registered".into()))
        );
        assert!(fake.written().is_empty());
    }

    #[test]
    fn a_write_the_console_does_not_ask_signed_goes_once_and_one_it_does_is_signed_then_sent() {
        let fake = Fake::console();
        write_if_asked(
            &fake,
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
            write(&fake, ORIGIN, "/api/x", b"{}"),
            Err(WriteError::Refused("the assertion did not verify".into()))
        );
    }
}
