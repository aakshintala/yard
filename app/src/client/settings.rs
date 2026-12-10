//! Settings (console-api.md Amendment (13)): `GET /api/settings`, and the writes its screens
//! make: an operating setting set or cleared, a passkey renamed or removed, an answer taken
//! back, and the three stopping controls.

use serde::Deserialize;
use serde_json::{Value, json};

use super::picture::{self, WriteError};
use super::{Fetch, Method, NoAnswer, ReadError};

/// `GET <origin>/api/settings`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<Settings, ReadError> {
    super::read(fetch, &format!("{origin}/api/settings"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Settings {
    pub operating: Vec<Operating>,
    #[serde(default)]
    pub kept: Vec<Kept>,
    pub files: Files,
}

/// An operating setting: the value in force, the file's, its bound as words, and who set it.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Operating {
    pub key: String,
    pub value: Value,
    pub default: Value,
    /// Shown as it is given; never parsed (D-326-1).
    #[serde(default)]
    pub bound: Option<String>,
    #[serde(default)]
    pub set_by: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub at: Option<i64>,
}

impl Operating {
    /// Set by `yard set`, not the file's value.
    pub fn is_set(&self) -> bool {
        self.set_by.is_some()
    }
}

/// A kept setting the console shows: changed only in the config file.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Kept {
    pub key: String,
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Files {
    pub used_bytes: u64,
}

impl Settings {
    pub fn kept(&self, key: &str) -> Option<&Value> {
        self.kept.iter().find(|k| k.key == key).map(|k| &k.value)
    }
}

/// `value` as `yard set` takes it: TOML, which a number, a string and a list of strings share
/// with JSON.
pub fn typed(value: &Value) -> String {
    value.to_string()
}

/// A one-use write to `<origin><path>`: the console's own challenge for this very request first
/// (`POST /auth/challenge`), then the write with its id in `X-Yard-Challenge`. With `signed_writes`
/// on the challenge asks for the passkey, which the app cannot give until its sign-in is built
/// (app.md, ticket 3); then nothing is sent.
fn signed(fetch: &dyn Fetch, origin: &str, path: &str, body: Value) -> Result<String, WriteError> {
    let body = body.to_string();
    let ask = json!({"method": "POST", "path": path, "body": body}).to_string();
    let answer = fetch
        .send(
            Method::Json,
            &format!("{origin}/auth/challenge"),
            ask.as_bytes(),
        )
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    if answer.status != 200 {
        // A refusal reads as any write's does: sign in, or the console's reason.
        return picture::written(answer).map(|w| w.text);
    }
    let challenge: Challenge = serde_json::from_str(&answer.body)
        .map_err(|_| WriteError::Refused("Yard did not give a challenge".into()))?;
    if challenge.assertion {
        return Err(WriteError::Refused(
            "This needs your passkey, which the app cannot give yet".into(),
        ));
    }
    let id = challenge
        .id
        .ok_or_else(|| WriteError::Refused("Yard did not give a challenge".into()))?;
    let answer = fetch
        .send_signed(&format!("{origin}{path}"), body.as_bytes(), &id)
        .map_err(|NoAnswer| WriteError::NoAnswer)?;
    picture::written(answer).map(|w| w.text)
}

#[derive(Deserialize)]
struct Challenge {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    assertion: bool,
}

/// A JSON write to `<origin><path>`; gives the console's words.
fn post(fetch: &dyn Fetch, origin: &str, path: &str, body: Value) -> Result<String, WriteError> {
    let body = body.to_string();
    picture::write(
        fetch,
        Method::Json,
        &format!("{origin}{path}"),
        body.as_bytes(),
    )
    .map(|w| w.text)
}

/// `POST /api/settings`: `value` as typed, as `yard set` takes it.
pub fn set(
    fetch: &dyn Fetch,
    origin: &str,
    key: &str,
    value: &str,
    why: &str,
) -> Result<String, WriteError> {
    post(
        fetch,
        origin,
        "/api/settings",
        json!({"key": key, "value": value, "why": why}),
    )
}

/// `POST /api/settings` with `clear`: back to the file's value.
pub fn clear(fetch: &dyn Fetch, origin: &str, key: &str, why: &str) -> Result<String, WriteError> {
    post(
        fetch,
        origin,
        "/api/settings",
        json!({"key": key, "clear": true, "why": why}),
    )
}

/// `POST /api/passkeys/{id}` with a new label.
pub fn rename(fetch: &dyn Fetch, origin: &str, id: i64, label: &str) -> Result<String, WriteError> {
    post(
        fetch,
        origin,
        &format!("/api/passkeys/{id}"),
        json!({"label": label}),
    )
}

/// `POST /api/passkeys/{id}` with `remove`.
pub fn remove(fetch: &dyn Fetch, origin: &str, id: i64) -> Result<String, WriteError> {
    post(
        fetch,
        origin,
        &format!("/api/passkeys/{id}"),
        json!({"remove": true}),
    )
}

/// `POST /api/decisions/{id}/retract`: "Not what I said".
pub fn retract(fetch: &dyn Fetch, origin: &str, decision: &str) -> Result<String, WriteError> {
    post(
        fetch,
        origin,
        &format!("/api/decisions/{decision}/retract"),
        json!({}),
    )
}

/// One of the stopping controls, with what it is pressed for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    RestartRole(String),
    StopLane { ticket: String, why: String },
    RestartWorkers,
}

/// `POST /api/actions/<action>`.
pub fn stop(fetch: &dyn Fetch, origin: &str, stop: &Stop) -> Result<String, WriteError> {
    let (action, body) = match stop {
        Stop::RestartRole(role) => ("restart-role", json!({"role": role})),
        Stop::StopLane { ticket, why } => ("stop-lane", json!({"ticket": ticket, "why": why})),
        Stop::RestartWorkers => ("restart-workers", json!({})),
    };
    signed(fetch, origin, &format!("/api/actions/{action}"), body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::Fake;

    const ORIGIN: &str = "https://yard.example.ts.net";

    fn sent(fake: &Fake) -> (String, Value) {
        let written = fake.written();
        let (method, url, body) = written.last().unwrap();
        assert_eq!(*method, Method::Json);
        (url.clone(), serde_json::from_slice(body).unwrap())
    }

    #[test]
    fn settings_reads_the_fixture() {
        let fake = Fake::console();
        let s = get(&fake, ORIGIN).unwrap();
        assert_eq!(fake.asked(), [format!("{ORIGIN}/api/settings")]);
        let errors = s
            .operating
            .iter()
            .find(|o| o.key == "limits.pass_errors")
            .unwrap();
        assert_eq!(typed(&errors.value), "5");
        assert_eq!(errors.bound.as_deref(), Some("1 to 20"));
        assert!(errors.is_set());
        let fix = &s.operating[0];
        assert_eq!(
            typed(&fix.value),
            r#"["fiber/codex/gpt-6.1-terra","claude-sonnet-5-5"]"#
        );
        assert_eq!(s.files.used_bytes, 251_658_240);
        assert_eq!(
            s.kept("console.files_max_total_bytes"),
            Some(&json!(1_073_741_824))
        );
    }

    #[test]
    fn a_stopping_write_asks_for_its_challenge_and_sends_it_with_the_write() {
        let fake = Fake::console();
        // The console refuses the write when it carries no challenge.
        let bare = fake
            .send(
                Method::Json,
                &format!("{ORIGIN}/api/actions/restart-workers"),
                b"{}",
            )
            .unwrap();
        assert_eq!(bare.status, 401);
        assert!(fake.written().is_empty());
        stop(&fake, ORIGIN, &Stop::RestartRole("design".into())).unwrap();
        // The challenge was asked for this request: the path and the body as sent.
        assert_eq!(
            fake.challenged(),
            [(
                "/api/actions/restart-role".to_owned(),
                r#"{"role":"design"}"#.to_owned()
            )]
        );
        assert_eq!(sent(&fake).0, format!("{ORIGIN}/api/actions/restart-role"));
        // With the passkey asked for, nothing is sent and the words say why.
        let fake = Fake::console();
        fake.require_assertion();
        let refused = stop(&fake, ORIGIN, &Stop::RestartWorkers);
        assert!(matches!(refused, Err(WriteError::Refused(w)) if w.contains("needs your passkey")));
        assert!(fake.written().is_empty());
        // No session: the challenge is refused as any write is.
        let fake = Fake::answering(401, r#"{"ok":false,"error":"sign_in"}"#);
        assert_eq!(
            stop(&fake, ORIGIN, &Stop::RestartWorkers),
            Err(WriteError::SignIn)
        );
    }

    #[test]
    fn each_write_sends_its_body() {
        let fake = Fake::console();
        set(&fake, ORIGIN, "limits.pass_errors", "4", "calmer").unwrap();
        assert_eq!(
            sent(&fake),
            (
                format!("{ORIGIN}/api/settings"),
                json!({"key": "limits.pass_errors", "value": "4", "why": "calmer"})
            )
        );
        clear(&fake, ORIGIN, "limits.pass_errors", "done").unwrap();
        assert_eq!(
            sent(&fake).1,
            json!({"key": "limits.pass_errors", "clear": true, "why": "done"})
        );
        rename(&fake, ORIGIN, 2, "work laptop").unwrap();
        assert_eq!(
            sent(&fake),
            (
                format!("{ORIGIN}/api/passkeys/2"),
                json!({"label": "work laptop"})
            )
        );
        remove(&fake, ORIGIN, 2).unwrap();
        assert_eq!(sent(&fake).1, json!({"remove": true}));
        retract(&fake, ORIGIN, "D-131-1").unwrap();
        assert_eq!(
            sent(&fake),
            (format!("{ORIGIN}/api/decisions/D-131-1/retract"), json!({}))
        );
        stop(&fake, ORIGIN, &Stop::RestartRole("design".into())).unwrap();
        assert_eq!(
            sent(&fake),
            (
                format!("{ORIGIN}/api/actions/restart-role"),
                json!({"role": "design"})
            )
        );
        let lane = Stop::StopLane {
            ticket: "t-41".into(),
            why: "wrong plan".into(),
        };
        stop(&fake, ORIGIN, &lane).unwrap();
        assert_eq!(
            sent(&fake),
            (
                format!("{ORIGIN}/api/actions/stop-lane"),
                json!({"ticket": "t-41", "why": "wrong plan"})
            )
        );
        stop(&fake, ORIGIN, &Stop::RestartWorkers).unwrap();
        assert_eq!(
            sent(&fake),
            (format!("{ORIGIN}/api/actions/restart-workers"), json!({}))
        );
    }
}
