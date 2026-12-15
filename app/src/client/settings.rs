//! Settings (console-api.md Amendment (13)): `GET /api/settings`, and the writes its screens
//! make: an operating setting set or cleared, a passkey renamed or removed, an answer taken
//! back, and the three stopping controls.

use serde::Deserialize;
use serde_json::{Value, json};

use super::picture::{self, WriteError};
use super::{Fetch, Method, ReadError, auth};
use crate::platform::Passkey;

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
    /// How the value is edited; none from a `yardd` older than the field.
    #[serde(default)]
    pub input: Option<Input>,
    #[serde(default)]
    pub set_by: Option<String>,
    #[serde(default)]
    pub why: Option<String>,
    #[serde(default)]
    pub at: Option<i64>,
}

/// How an operating setting's value is edited (console-api.md, `GET /api/settings`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Input {
    /// A whole number of `unit` (`count`, `seconds`, `minutes`, `days` or `percent`).
    Int {
        min: i64,
        max: Option<i64>,
        unit: String,
        /// 0 is also held: the setting is turned off.
        #[serde(default)]
        off: bool,
    },
    Bytes {
        min: u64,
        max: u64,
    },
    /// An ordered list of models from the pool.
    Models {
        choices: Vec<Choice>,
        /// The families the file's lists must keep apart, for the steps the rule names.
        #[serde(default)]
        family: Option<Family>,
    },
    /// One model from the pool, or none.
    Model {
        choices: Vec<Choice>,
    },
    /// One of the configured roles, or with `many` an ordered list of them: the first takes the
    /// alert, the rest get copies.
    Role {
        choices: Vec<String>,
        #[serde(default)]
        many: bool,
    },
    /// One or more file kinds.
    Kinds {
        choices: Vec<String>,
    },
}

/// The family rule (models.md): each reviewer list needs a model whose family no author list
/// holds. Each list is the families of its models, in order.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "as", rename_all = "lowercase")]
pub enum Family {
    /// The key is a build or fix list: `authors` are the families of the author lists it leaves
    /// as they are, `reviews` the families of every review, behaviour and verify list.
    Author {
        authors: Vec<String>,
        reviews: Vec<Vec<String>>,
    },
    /// The key is a review, behaviour or verify list: `authors` are the families of every author
    /// list.
    Reviewer { authors: Vec<String> },
}

impl Family {
    /// Whether a list of `families` may stand under this rule.
    pub fn allows(&self, families: &[String]) -> bool {
        let outside = |list: &[String], held: &[String]| list.iter().any(|f| !held.contains(f));
        match self {
            Family::Author { authors, reviews } => {
                let held: Vec<String> = authors.iter().chain(families).cloned().collect();
                reviews.iter().all(|review| outside(review, &held))
            }
            Family::Reviewer { authors } => outside(families, authors),
        }
    }
}

/// A model of the pool: its name, as `yard set` takes it, and the name shown.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Choice {
    pub name: String,
    pub display: String,
    #[serde(default)]
    pub family: Option<String>,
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
    /// The value of `key`, whether the console lists it as an operating setting (the file size,
    /// total and kinds are) or as a kept one.
    pub fn kept(&self, key: &str) -> Option<&Value> {
        let operating = self
            .operating
            .iter()
            .find(|o| o.key == key)
            .map(|o| &o.value);
        operating.or_else(|| self.kept.iter().find(|k| k.key == key).map(|k| &k.value))
    }
}

/// `value` as `yard set` takes it: TOML, which a number, a string and a list of strings share
/// with JSON.
pub fn typed(value: &Value) -> String {
    value.to_string()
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

/// `POST /api/settings`: `value` as the typed JSON the console takes, a number, a name or a list.
pub fn set(
    fetch: &dyn Fetch,
    origin: &str,
    key: &str,
    value: &Value,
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

/// `POST /api/actions/<action>`, a one-use write: each press asks for its own challenge, and for
/// the device's passkey over it when `yardd` has `signed_writes` on ([`auth::signed`]).
pub fn stop(
    fetch: &dyn Fetch,
    passkey: &dyn Passkey,
    origin: &str,
    stop: &Stop,
) -> Result<String, WriteError> {
    let (action, body) = match stop {
        Stop::RestartRole(role) => ("restart-role", json!({"role": role})),
        Stop::StopLane { ticket, why } => ("stop-lane", json!({"ticket": ticket, "why": why})),
        Stop::RestartWorkers => ("restart-workers", json!({})),
    };
    auth::signed(
        fetch,
        passkey,
        origin,
        &format!("/api/actions/{action}"),
        &body,
    )
    .map(|w| w.text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys};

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
            .find(|o| o.key == "jobs.job_timeout_secs")
            .unwrap();
        assert_eq!(typed(&errors.value), "7200");
        assert_eq!(errors.bound.as_deref(), Some("60 to 86400"));
        assert!(errors.is_set());
        let fix = &s.operating[0];
        assert_eq!(
            typed(&fix.value),
            r#"["fiber/codex/gpt-6.1-terra","claude-sonnet-5-5"]"#
        );
        assert_eq!(s.files.used_bytes, 251_658_240);
        assert_eq!(
            s.kept("console.files_max_total_bytes"),
            Some(&json!(5_000_000_000u64))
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
        stop(
            &fake,
            &Passkeys::signing(),
            ORIGIN,
            &Stop::RestartRole("design".into()),
        )
        .unwrap();
        // The challenge was asked for this request: the path and the body as sent.
        assert_eq!(
            fake.challenged(),
            [(
                "/api/actions/restart-role".to_owned(),
                r#"{"role":"design"}"#.to_owned()
            )]
        );
        assert_eq!(sent(&fake).0, format!("{ORIGIN}/api/actions/restart-role"));
        // With `signed_writes` on the passkey signs the challenge, and the assertion is what
        // goes with the write: the console accepts nothing else.
        let fake = Fake::console();
        fake.require_assertion();
        let passkey = Passkeys::signing();
        stop(&fake, &passkey, ORIGIN, &Stop::RestartWorkers).unwrap();
        assert_eq!(passkey.asked(), ["c-1"]);
        assert_eq!(fake.written().len(), 1, "one write, with the assertion");
        assert!(fake.heads()[0].iter().any(|(n, _)| n == "X-Yard-Assertion"));
        // A passkey the owner closes sends nothing.
        let fake = Fake::console();
        fake.require_assertion();
        let refused = stop(
            &fake,
            &Passkeys::cancelling(),
            ORIGIN,
            &Stop::RestartWorkers,
        );
        assert!(matches!(refused, Err(WriteError::Refused(_))));
        assert!(
            fake.written().is_empty(),
            "nothing is sent without the assertion"
        );
        // No session: the challenge is refused as any write is.
        let fake = Fake::answering(401, r#"{"ok":false,"error":"sign_in"}"#);
        assert_eq!(
            stop(&fake, &Passkeys::signing(), ORIGIN, &Stop::RestartWorkers),
            Err(WriteError::SignIn)
        );
    }

    #[test]
    fn each_setting_reads_its_input() {
        let s = get(&Fake::console(), ORIGIN).unwrap();
        let input = |key: &str| {
            s.operating
                .iter()
                .find(|o| o.key == key)
                .and_then(|o| o.input.clone())
                .unwrap()
        };
        assert_eq!(
            input("jobs.job_timeout_secs"),
            Input::Int {
                min: 60,
                max: Some(86400),
                unit: "seconds".into(),
                off: false
            }
        );
        assert_eq!(
            input("waits.ci_minutes"),
            Input::Int {
                min: 1,
                max: None,
                unit: "minutes".into(),
                off: false
            }
        );
        assert_eq!(
            input("console.file_max_bytes"),
            Input::Bytes {
                min: 1024,
                max: 104_857_600
            }
        );
        let Input::Models { choices, .. } = input("models.fix") else {
            panic!("models.fix is a list of models");
        };
        assert_eq!(choices[0].display, "Claude Opus 5.5");
        assert!(matches!(input("roles.surveyor.model"), Input::Model { .. }));
        assert!(
            matches!(input("alerts.host"), Input::Role { choices, many: true } if choices.contains(&"switchyard".to_owned()))
        );
        assert!(
            matches!(input("console.file_kinds"), Input::Kinds { choices } if choices.len() == 11)
        );

        assert!(matches!(
            input("service.lane_wait_move_secs"),
            Input::Int {
                min: 300,
                max: Some(86400),
                off: true,
                ..
            }
        ));
        assert!(matches!(
            input("console.yardd_replies_to"),
            Input::Role { many: false, .. }
        ));
    }

    #[test]
    fn the_family_rule_is_read_and_applied() {
        let s = get(&Fake::console(), ORIGIN).unwrap();
        let family = |key: &str| match s.operating.iter().find(|o| o.key == key).unwrap().input {
            Some(Input::Models { ref family, .. }) => family.clone().unwrap(),
            _ => panic!("{key} is a list of models"),
        };
        let f = |words: &[&str]| words.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        // An author list: the build's anthropic and the reviews' google stay apart from it.
        let fix = family("models.fix");
        assert!(fix.allows(&f(&["anthropic"])));
        assert!(
            fix.allows(&f(&["anthropic", "openai"])),
            "the deep review keeps google"
        );
        assert!(
            !fix.allows(&f(&["google"])),
            "the small review would have no family outside"
        );
        // A reviewer list: it needs a family outside every author list.
        let small = family("models.review.small");
        assert!(small.allows(&f(&["google"])));
        assert!(!small.allows(&f(&["openai", "anthropic"])));
        assert!(!small.allows(&[]));
    }

    #[test]
    fn each_write_sends_its_body() {
        let fake = Fake::console();
        set(&fake, ORIGIN, "jobs.job_timeout_secs", &json!(4), "calmer").unwrap();
        assert_eq!(
            sent(&fake),
            (
                format!("{ORIGIN}/api/settings"),
                json!({"key": "jobs.job_timeout_secs", "value": 4, "why": "calmer"})
            )
        );
        clear(&fake, ORIGIN, "jobs.job_timeout_secs", "done").unwrap();
        assert_eq!(
            sent(&fake).1,
            json!({"key": "jobs.job_timeout_secs", "clear": true, "why": "done"})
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
        stop(
            &fake,
            &Passkeys::signing(),
            ORIGIN,
            &Stop::RestartRole("design".into()),
        )
        .unwrap();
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
        stop(&fake, &Passkeys::signing(), ORIGIN, &lane).unwrap();
        assert_eq!(
            sent(&fake),
            (
                format!("{ORIGIN}/api/actions/stop-lane"),
                json!({"ticket": "t-41", "why": "wrong plan"})
            )
        );
        stop(&fake, &Passkeys::signing(), ORIGIN, &Stop::RestartWorkers).unwrap();
        assert_eq!(
            sent(&fake),
            (format!("{ORIGIN}/api/actions/restart-workers"), json!({}))
        );
    }
}
