//! `GET /api/system`: the parts Home's status line and Settings read, and the answers roles
//! recorded in the owner's name, with `POST /api/decisions/{id}/confirm` and `/retract` for one
//! that is pending.

use serde::Deserialize;

use super::picture::{WriteError, write};
use super::{Fetch, Method, ReadError, signed};
use crate::platform::Passkey as Signer;

/// `GET <origin>/api/system`.
pub fn get(fetch: &dyn Fetch, origin: &str) -> Result<System, ReadError> {
    super::read(fetch, &format!("{origin}/api/system"))
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct System {
    pub hosts: Vec<Host>,
    pub mains: Vec<Main>,
    #[serde(default)]
    pub trouble: Vec<Trouble>,
    #[serde(default)]
    pub passkeys: Vec<Passkey>,
    #[serde(default)]
    pub backup: Option<Backup>,
    #[serde(default)]
    pub recorded_answers: Vec<Recorded>,
    #[serde(default)]
    pub running: Vec<Running>,
    /// `yardd`'s version.
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Passkey {
    /// Its row id, as `POST /api/passkeys/{id}` takes it (D-326-3).
    pub id: i64,
    pub label: String,
    /// `built_in`, `separate`, or `unknown`. Settings does not draw it: every passkey has its row.
    pub kind: String,
    #[serde(default)]
    pub last_used_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Backup {
    #[serde(default)]
    pub last_at: Option<i64>,
    pub target: String,
    #[serde(default)]
    pub nightly_at: Option<i64>,
    #[serde(default)]
    pub nightly_ok: Option<bool>,
}

/// A ticket in flight.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Running {
    pub ticket: String,
    pub title: String,
    pub step: String,
    #[serde(default)]
    pub host: Option<String>,
    #[serde(default)]
    pub since: Option<i64>,
}

/// `POST <origin>/api/decisions/<decision>/confirm`: the record is what the owner said.
pub fn confirm(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    decision: &str,
) -> Result<(), WriteError> {
    decide(fetch, passkey, origin, decision, "confirm")
}

/// `POST <origin>/api/decisions/<decision>/retract`: it is not what the owner said.
pub fn retract(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    decision: &str,
) -> Result<(), WriteError> {
    decide(fetch, passkey, origin, decision, "retract")
}

fn decide(
    fetch: &dyn Fetch,
    passkey: &dyn Signer,
    origin: &str,
    decision: &str,
    what: &str,
) -> Result<(), WriteError> {
    // A decision is named `D-<ticket>-<n>` or `D-P<topic>-<n>`: anything else is not sent.
    if decision.is_empty()
        || !decision
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return Err(WriteError::Refused("no such answer".into()));
    }
    let path = format!("/api/decisions/{decision}/{what}");
    match what {
        // Confirming approves a keep-list item: signed, as an answer to such a question is
        // (console-api.md, Each signed write). Retracting is a session write.
        "confirm" => signed::write(fetch, passkey, origin, &path, b"{}").map(|_| ()),
        _ => write(fetch, Method::Json, &format!("{origin}{path}"), b"{}").map(|_| ()),
    }
}

/// An answer a role recorded in the owner's name (identities.md section 4a).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Recorded {
    pub decision: String,
    /// The owner's words, quoted.
    pub text: String,
    pub role: String,
    pub said_at: i64,
    /// When the role recorded it.
    #[serde(default)]
    pub recorded_at: i64,
    #[serde(default)]
    pub retracted: bool,
    #[serde(default)]
    pub asked: Option<String>,
    #[serde(default)]
    pub covers: Option<String>,
    /// `once`, `until` or `standing`.
    #[serde(default)]
    pub life: String,
    #[serde(default)]
    pub until: Option<i64>,
    #[serde(default)]
    pub ends_when: Option<String>,
    #[serde(default)]
    pub keep_list: Option<String>,
    /// The roles it lets act.
    #[serde(default, rename = "for")]
    pub roles: Vec<String>,
    /// `pending`, `holds`, `used`, `expired`, `ended`, `replaced` or `retracted`.
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Host {
    pub lanes: u32,
    pub lanes_busy: u32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Main {
    pub repo: String,
    /// `green`, `red` or `running`.
    pub state: String,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Trouble {
    /// `unstarted`, `untriaged`, or a kind the app does not know yet.
    pub kind: String,
    pub role: String,
    pub count: u32,
    pub since: i64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Fake, Passkeys};

    #[test]
    fn system_reads_the_fixture() {
        let fake = Fake::console();
        let s = get(&fake, "https://yard.example.ts.net").unwrap();
        assert_eq!(fake.asked(), ["https://yard.example.ts.net/api/system"]);
        assert_eq!(s.hosts.len(), 2);
        assert_eq!(s.mains[0].repo, "fiber");
        assert_eq!(s.trouble[0].kind, "unstarted");
        assert_eq!(
            (s.passkeys[0].id, s.passkeys[0].label.as_str()),
            (2, "laptop")
        );
        assert_eq!(s.version.as_deref(), Some("0.1.0"));
        assert_eq!(s.running[0].ticket, "t-41");
        assert_eq!(s.recorded_answers[0].decision, "D-131-1");
        assert_eq!(s.recorded_answers[0].state, "pending");
        assert_eq!(
            s.recorded_answers[0].keep_list.as_deref(),
            Some("credentials")
        );
    }

    #[test]
    fn confirm_and_retract_post_an_empty_body_to_the_decision() {
        let fake = Fake::console();
        confirm(&fake, &Passkeys::signing(), "https://y", "D-131-1").unwrap();
        retract(&fake, &Passkeys::signing(), "https://y", "D-P412-1").unwrap();
        let written = fake.written();
        assert_eq!(written[0].1, "https://y/api/decisions/D-131-1/confirm");
        assert_eq!(written[1].1, "https://y/api/decisions/D-P412-1/retract");
        // Confirming approves a keep-list item: it carries a challenge for this very request.
        // Retracting is a session write.
        assert_eq!(
            fake.headers(),
            [(
                "https://y/api/decisions/D-131-1/confirm".to_owned(),
                "X-Yard-Challenge: c-1".to_owned()
            )]
        );
        assert_eq!(fake.challenges().len(), 1);
        assert!(fake.challenges()[0].contains("/api/decisions/D-131-1/confirm"));
        assert!(
            written
                .iter()
                .all(|(m, _, b)| *m == Method::Json && b == b"{}")
        );
    }

    #[test]
    fn a_decision_name_that_is_not_one_is_not_sent() {
        let fake = Fake::console();
        assert!(confirm(&fake, &Passkeys::signing(), "https://y", "../x").is_err());
        assert!(fake.written().is_empty());
    }
}
