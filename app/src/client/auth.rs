//! Signing in with the passkey (app.md, Sign-in; console-api.md, Passkey), and the one-use
//! challenge a signed write carries.
//!
//! Sign-in asks `POST /auth/login/options`, has the device's passkey answer it, and posts the
//! assertion to `POST /auth/login` with `"token": true`: the answer's token is the session, sent
//! from then on as `Authorization: Bearer`. The two sign-in requests carry the console's own
//! origin in `Origin`, as the page's do, and no token: they come before any session, and `yardd`
//! holds a request with no live session to its `Origin` rule.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::picture::{self, WriteError, Written};
use super::{Fetch, Method, NoAnswer};
use crate::platform::{Passkey, PasskeyError};

/// Why sign-in did not give a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failed {
    /// The owner closed the device's prompt.
    Cancelled,
    /// `yardd` has no passkey registered (409).
    NoPasskey,
    /// `yardd` holds too many challenges (503).
    Busy,
    /// Nothing answered.
    Unreachable,
    /// Refused, or the device failed: the words say why.
    Refused(String),
}

impl Failed {
    /// The line the sign-in sheet shows.
    pub(crate) fn line(&self) -> String {
        match self {
            Failed::Cancelled => "Sign-in was cancelled.".into(),
            Failed::NoPasskey => "No passkey is registered for Yard yet.".into(),
            Failed::Busy => "Yard cannot sign you in right now. Try again in a moment.".into(),
            Failed::Unreachable => {
                "Cannot reach Yard. Check that this device is on the tailnet.".into()
            }
            Failed::Refused(why) => format!("Sign-in did not work: {why}"),
        }
    }
}

/// `POST <url>` with JSON `body` and `headers`: the status and the JSON answer (`null` when the
/// body is not JSON).
fn post(
    fetch: &dyn Fetch,
    url: &str,
    body: &Value,
    headers: &[(&str, &str)],
) -> Result<(u16, Value), NoAnswer> {
    let answer = fetch.send_with(Method::Json, url, body.to_string().as_bytes(), headers)?;
    let json = serde_json::from_str(&answer.body).unwrap_or(Value::Null);
    Ok((answer.status, json))
}

/// What a refusal says: its `detail`, else its `error`, else the status.
fn why(status: u16, answer: &Value) -> String {
    answer["detail"]
        .as_str()
        .or(answer["error"].as_str())
        .map_or_else(|| format!("Yard answered {status}"), str::to_owned)
}

fn refused(status: u16, answer: &Value) -> Failed {
    match status {
        409 => Failed::NoPasskey,
        503 => Failed::Busy,
        _ => Failed::Refused(why(status, answer)),
    }
}

/// The device's assertion over the request options in `options["publicKey"]`.
fn assert(passkey: &dyn Passkey, options: &Value) -> Result<Value, Failed> {
    let Some(asked) = options.get("publicKey") else {
        return Err(Failed::Refused("Yard sent no passkey options".into()));
    };
    passkey.get(asked).map_err(|e| match e {
        PasskeyError::Cancelled => Failed::Cancelled,
        PasskeyError::Failed(why) => Failed::Refused(why),
    })
}

/// Signs in at `origin` with the device's passkey and gives the session's token. The token
/// `fetch` held is dropped first: it was refused, and a token that is no live session is
/// refused on every request.
pub(crate) fn sign_in(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
) -> Result<String, Failed> {
    fetch.set_token(origin, None);
    let from = [("Origin", origin)];
    let (status, options) = post(
        fetch,
        &format!("{origin}/auth/login/options"),
        &json!({}),
        &from,
    )
    .map_err(|NoAnswer| Failed::Unreachable)?;
    if status != 200 {
        return Err(refused(status, &options));
    }
    let credential = assert(passkey, &options)?;
    let body = json!({ "credential": credential, "token": true });
    let (status, answer) = post(fetch, &format!("{origin}/auth/login"), &body, &from)
        .map_err(|NoAnswer| Failed::Unreachable)?;
    if status != 200 {
        return Err(refused(status, &answer));
    }
    answer["token"]
        .as_str()
        .filter(|t| !t.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| Failed::Refused("Yard gave no session".into()))
}

/// Why enrolling did not add a passkey (app.md, Enrol with a code).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum EnrolFailed {
    /// 401: the code is unknown, used or expired; `yardd` does not say which.
    WrongCode,
    /// 400: the new passkey did not verify. The code is still good.
    NotAccepted,
    /// The owner closed the device's prompt.
    Cancelled,
    /// 503.
    Busy,
    /// Nothing answered.
    Unreachable,
    /// Refused otherwise, or the device failed: the words say why.
    Refused(String),
}

impl EnrolFailed {
    /// The line under the sheet's field; none for a cancelled prompt, which leaves the sheet
    /// as it was.
    pub(crate) fn line(&self) -> Option<String> {
        Some(match self {
            EnrolFailed::Cancelled => return None,
            EnrolFailed::WrongCode => {
                "That code is wrong, used or expired. Run yard owner enroll for a new one.".into()
            }
            EnrolFailed::NotAccepted => "This device's passkey wasn't accepted. Try again.".into(),
            EnrolFailed::Busy => "Yard can't enrol right now. Try again in a minute.".into(),
            EnrolFailed::Unreachable => {
                "Can't reach yard. Check this device is on the tailnet.".into()
            }
            EnrolFailed::Refused(why) => format!("Not enrolled: {why}"),
        })
    }
}

fn enrol_refused(status: u16, answer: &Value) -> EnrolFailed {
    match status {
        401 => EnrolFailed::WrongCode,
        400 => EnrolFailed::NotAccepted,
        503 => EnrolFailed::Busy,
        _ => EnrolFailed::Refused(why(status, answer)),
    }
}

/// [`enrol_while`] with nobody to cancel it.
#[cfg(test)]
pub(crate) fn enrol(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    code: &str,
) -> Result<(), EnrolFailed> {
    enrol_while(fetch, passkey, origin, code, &|| true)
}

/// Trades the one-time `code` from `yard owner enroll` for a passkey made on this device, as
/// the enrol page does: `POST /auth/enrol/options`, the device's create call, `POST /auth/enrol`
/// (console-api.md, Enrol). Both requests carry the console's own origin in `Origin`. Enrolling
/// does not sign in: the token `fetch` holds, if any, is left as it was. Stops, as a cancelled
/// prompt does, once `live` says the owner has cancelled: before the device prompt, and before
/// the write that spends the code.
pub(crate) fn enrol_while(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    code: &str,
    live: &dyn Fn() -> bool,
) -> Result<(), EnrolFailed> {
    let from = [("Origin", origin)];
    let code = code.trim();
    let (status, options) = post(
        fetch,
        &format!("{origin}/auth/enrol/options"),
        &json!({ "code": code }),
        &from,
    )
    .map_err(|NoAnswer| EnrolFailed::Unreachable)?;
    if status != 200 {
        return Err(enrol_refused(status, &options));
    }
    let Some(asked) = options.get("publicKey") else {
        return Err(EnrolFailed::Refused("Yard sent no passkey options".into()));
    };
    if !live() {
        return Err(EnrolFailed::Cancelled);
    }
    let credential = passkey.create(asked).map_err(|e| match e {
        PasskeyError::Cancelled => EnrolFailed::Cancelled,
        PasskeyError::Failed(why) => EnrolFailed::Refused(why),
    })?;
    if !live() {
        return Err(EnrolFailed::Cancelled);
    }
    let body = json!({ "code": code, "credential": credential });
    let (status, answer) = post(fetch, &format!("{origin}/auth/enrol"), &body, &from)
        .map_err(|NoAnswer| EnrolFailed::Unreachable)?;
    if status != 200 {
        return Err(enrol_refused(status, &answer));
    }
    Ok(())
}

/// The header that makes the write of `body` to `path` one-use: a fresh challenge from
/// `POST /auth/challenge` and, when `yardd` asks for one (`[console] signed_writes` on), a fresh
/// assertion over it (console-api.md, Each signed write). Each write asks again.
pub(crate) fn one_use(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    path: &str,
    body: &str,
) -> Result<(&'static str, String), WriteError> {
    let asked = json!({ "method": "POST", "path": path, "body": body });
    let (status, answer) = post(fetch, &format!("{origin}/auth/challenge"), &asked, &[])
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    if status == 401 && answer["error"] == "sign_in" {
        return Err(WriteError::SignIn);
    }
    if status != 200 {
        return Err(WriteError::Refused(why(status, &answer)));
    }
    if answer["assertion"] != true {
        return match answer["id"].as_str() {
            Some(id) => Ok(("X-Yard-Challenge", id.to_owned())),
            None => Err(WriteError::Refused("Yard gave no challenge".into())),
        };
    }
    let assertion = assert(passkey, &answer).map_err(|e| match e {
        Failed::Cancelled => WriteError::Refused("the passkey was not given".into()),
        other => WriteError::Refused(other.line()),
    })?;
    Ok(("X-Yard-Assertion", STANDARD.encode(assertion.to_string())))
}

/// A signed write: `POST <origin><path>` with JSON `body`, carrying its [`one_use`] header.
pub(crate) fn signed(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    path: &str,
    body: &Value,
) -> Result<Written, WriteError> {
    let text = body.to_string();
    let (name, value) = one_use(fetch, passkey, origin, path, &text)?;
    picture::write_with(
        fetch,
        Method::Json,
        &format!("{origin}{path}"),
        text.as_bytes(),
        &[(name, &value)],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys};

    const ORIGIN: &str = "https://yard.example.ts.net";
    const OPTIONS: &str = r#"{"publicKey":{"challenge":"c-login","rpId":"yard.example.ts.net"}}"#;

    fn console() -> Fake {
        let fake = Fake::console();
        fake.answer_auth("/auth/login/options", 200, OPTIONS);
        fake.answer_auth(
            "/auth/login",
            200,
            r#"{"ok":true,"text":"Signed in with phone","token":"tok-1","expires_at":1}"#,
        );
        fake
    }

    #[test]
    fn enrol_cancelled_while_the_prompt_is_up_does_not_spend_the_code() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        struct Cancels<'a>(&'a AtomicBool);
        impl Passkey for Cancels<'_> {
            fn get(&self, _: &Value) -> Result<Value, crate::platform::PasskeyError> {
                unreachable!()
            }
            fn create(&self, _: &Value) -> Result<Value, crate::platform::PasskeyError> {
                self.0.store(false, SeqCst);
                Ok(json!({"id": "x"}))
            }
        }
        let fake = console();
        fake.answer_auth(
            "/auth/enrol/options",
            200,
            r#"{"publicKey":{"challenge":"c"}}"#,
        );
        fake.answer_auth(
            "/auth/enrol",
            200,
            r#"{"ok":true,"text":"Passkey registered"}"#,
        );
        let live = AtomicBool::new(true);
        let r = enrol_while(&fake, &Cancels(&live), ORIGIN, "abc", &|| live.load(SeqCst));
        assert_eq!(r, Err(EnrolFailed::Cancelled));
        assert!(
            fake.written()
                .iter()
                .all(|w| w.1 != format!("{ORIGIN}/auth/enrol"))
        );
    }

    #[test]
    fn sign_in_asks_the_options_has_the_device_sign_and_takes_the_token() {
        let fake = console();
        fake.set_token(ORIGIN, Some("old".into()));
        let passkey = Passkeys::signing();
        assert_eq!(sign_in(&fake, &passkey, ORIGIN), Ok("tok-1".into()));
        let written = fake.written();
        assert_eq!(written[0].1, format!("{ORIGIN}/auth/login/options"));
        assert_eq!(written[1].1, format!("{ORIGIN}/auth/login"));
        let body: Value = serde_json::from_slice(&written[1].2).unwrap();
        assert_eq!(body["token"], true);
        assert_eq!(body["credential"]["for"], "c-login");
        assert_eq!(passkey.asked(), ["c-login"]);
        // Both go with the console's own origin and no token: there is no session yet.
        for head in &fake.heads()[..2] {
            assert!(head.contains(&("Origin".into(), ORIGIN.into())), "{head:?}");
            assert!(!head.iter().any(|(n, _)| n == "Authorization"), "{head:?}");
        }
    }

    #[test]
    fn each_refusal_says_its_own_line() {
        for (status, failed) in [
            (409, Failed::NoPasskey),
            (503, Failed::Busy),
            (500, Failed::Refused("Yard answered 500".into())),
        ] {
            let fake = console();
            fake.answer_auth("/auth/login/options", status, "{}");
            assert_eq!(sign_in(&fake, &Passkeys::signing(), ORIGIN), Err(failed));
        }
        assert_eq!(
            sign_in(&Fake::silent(), &Passkeys::signing(), ORIGIN),
            Err(Failed::Unreachable)
        );
        let fake = console();
        assert_eq!(
            sign_in(&fake, &Passkeys::cancelling(), ORIGIN),
            Err(Failed::Cancelled)
        );
        assert_eq!(fake.written().len(), 1, "nothing is posted after a cancel");
        let fake = console();
        fake.answer_auth(
            "/auth/login",
            401,
            r#"{"ok":false,"error":"sign_in","detail":"that passkey is not this Yard's"}"#,
        );
        assert_eq!(
            sign_in(&fake, &Passkeys::signing(), ORIGIN),
            Err(Failed::Refused("that passkey is not this Yard's".into()))
        );
    }

    #[test]
    fn each_line_is_the_one_the_sheet_shows() {
        assert_eq!(Failed::Cancelled.line(), "Sign-in was cancelled.");
        assert_eq!(
            Failed::NoPasskey.line(),
            "No passkey is registered for Yard yet."
        );
        assert_eq!(
            Failed::Busy.line(),
            "Yard cannot sign you in right now. Try again in a moment."
        );
        assert_eq!(
            Failed::Unreachable.line(),
            "Cannot reach Yard. Check that this device is on the tailnet."
        );
    }

    const CREATE: &str =
        r#"{"publicKey":{"challenge":"c-make","rp":{"id":"yard.example.ts.net"}}}"#;

    fn enrolling() -> Fake {
        let fake = Fake::console();
        fake.answer_auth("/auth/enrol/options", 200, CREATE);
        fake.answer_auth(
            "/auth/enrol",
            200,
            r#"{"ok":true,"text":"Passkey registered: phone"}"#,
        );
        fake
    }

    #[test]
    fn enrol_sends_the_code_has_the_device_make_a_passkey_and_posts_it() {
        let fake = enrolling();
        fake.set_token(ORIGIN, Some("tok-1".into()));
        let passkey = Passkeys::signing();
        assert_eq!(enrol(&fake, &passkey, ORIGIN, " abcde-12345 "), Ok(()));
        let written = fake.written();
        assert_eq!(written[0].1, format!("{ORIGIN}/auth/enrol/options"));
        let asked: Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(asked, json!({ "code": "abcde-12345" }));
        assert_eq!(passkey.asked(), ["create:c-make"]);
        assert_eq!(written[1].1, format!("{ORIGIN}/auth/enrol"));
        let sent: Value = serde_json::from_slice(&written[1].2).unwrap();
        assert_eq!(sent["code"], "abcde-12345");
        assert_eq!(sent["credential"]["made_for"], "c-make");
        for head in &fake.heads()[..2] {
            assert!(head.contains(&("Origin".into(), ORIGIN.into())), "{head:?}");
        }
        assert_eq!(written.len(), 2);
        // Enrolling is not signing in: the session held is kept.
        assert_eq!(fake.token(ORIGIN).as_deref(), Some("tok-1"));
    }

    #[test]
    fn each_enrol_refusal_says_its_own_line() {
        let wrong = "That code is wrong, used or expired. Run yard owner enroll for a new one.";
        let busy = "Yard can't enrol right now. Try again in a minute.";
        for (path, status, failed, line) in [
            ("/auth/enrol/options", 401, EnrolFailed::WrongCode, wrong),
            ("/auth/enrol", 401, EnrolFailed::WrongCode, wrong),
            (
                "/auth/enrol",
                400,
                EnrolFailed::NotAccepted,
                "This device's passkey wasn't accepted. Try again.",
            ),
            ("/auth/enrol/options", 503, EnrolFailed::Busy, busy),
        ] {
            let fake = enrolling();
            fake.answer_auth(path, status, r#"{"ok":false}"#);
            let got = enrol(&fake, &Passkeys::signing(), ORIGIN, "abcde-12345");
            assert_eq!(got, Err(failed.clone()), "{path} {status}");
            assert_eq!(failed.line().as_deref(), Some(line));
        }
        assert_eq!(
            enrol(&Fake::silent(), &Passkeys::signing(), ORIGIN, "x"),
            Err(EnrolFailed::Unreachable)
        );
        assert_eq!(
            EnrolFailed::Unreachable.line().as_deref(),
            Some("Can't reach yard. Check this device is on the tailnet.")
        );
        let fake = enrolling();
        assert_eq!(
            enrol(&fake, &Passkeys::cancelling(), ORIGIN, "x"),
            Err(EnrolFailed::Cancelled)
        );
        assert_eq!(
            EnrolFailed::Cancelled.line(),
            None,
            "a cancel shows no line"
        );
        assert_eq!(fake.written().len(), 1, "nothing is posted after a cancel");
    }

    /// `[console] signed_writes` on: each challenge comes with fresh request options.
    fn signing_console() -> Fake {
        let fake = Fake::console();
        fake.answer_auth_each(
            "/auth/challenge",
            200,
            &[
                r#"{"assertion":true,"publicKey":{"challenge":"c-1","rpId":"yard.example.ts.net"}}"#,
                r#"{"assertion":true,"publicKey":{"challenge":"c-2","rpId":"yard.example.ts.net"}}"#,
            ],
        );
        fake.answer_writes(200, r#"{"ok":true,"text":"Done"}"#);
        fake
    }

    #[test]
    fn a_signed_write_asks_for_a_fresh_assertion_each_time() {
        let fake = signing_console();
        fake.set_token(ORIGIN, Some("tok-1".into()));
        let passkey = Passkeys::signing();
        let path = "/api/actions/pause";
        signed(&fake, &passkey, ORIGIN, path, &json!({})).unwrap();
        signed(&fake, &passkey, ORIGIN, path, &json!({})).unwrap();
        // Two challenges, each signed once, each sent on its own write.
        assert_eq!(passkey.asked(), ["c-1", "c-2"]);
        let written = fake.written();
        let urls: Vec<&str> = written.iter().map(|w| w.1.as_str()).collect();
        let challenge = format!("{ORIGIN}/auth/challenge");
        let write = format!("{ORIGIN}{path}");
        assert_eq!(urls, [&challenge, &write, &challenge, &write]);
        let asked: Value = serde_json::from_slice(&written[0].2).unwrap();
        assert_eq!(asked, json!({"method": "POST", "path": path, "body": "{}"}));
        let heads = fake.heads();
        for (head, challenge) in [(&heads[1], "c-1"), (&heads[3], "c-2")] {
            let (_, value) = head.iter().find(|(n, _)| n == "X-Yard-Assertion").unwrap();
            let sent: Value = serde_json::from_slice(&STANDARD.decode(value).unwrap()).unwrap();
            assert_eq!(sent["for"], challenge);
            assert!(head.contains(&("Authorization".into(), "Bearer tok-1".into())));
        }
    }

    #[test]
    fn with_signed_writes_off_the_challenge_id_goes_and_no_passkey_is_asked() {
        let fake = Fake::console();
        fake.answer_auth("/auth/challenge", 200, r#"{"id":"c-9","assertion":false}"#);
        let passkey = Passkeys::signing();
        signed(&fake, &passkey, ORIGIN, "/api/actions/pause", &json!({})).unwrap();
        assert!(passkey.asked().is_empty());
        let head = &fake.heads()[1];
        assert!(head.contains(&("X-Yard-Challenge".into(), "c-9".into())));
    }

    #[test]
    fn a_signed_write_with_no_session_asks_for_sign_in() {
        let fake = Fake::console();
        fake.answer_auth("/auth/challenge", 401, r#"{"ok":false,"error":"sign_in"}"#);
        assert_eq!(
            signed(
                &fake,
                &Passkeys::signing(),
                ORIGIN,
                "/api/actions/pause",
                &json!({})
            ),
            Err(WriteError::SignIn)
        );
        assert_eq!(fake.written().len(), 1, "the write itself is not sent");
    }
}
