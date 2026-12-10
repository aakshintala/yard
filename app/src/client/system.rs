//! `GET /api/system`: the parts Home's status line and Settings read.

use serde::Deserialize;

use super::{Fetch, ReadError};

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
    /// `built_in`, `separate`, or `unknown`, which Settings leaves out.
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

/// An answer a role recorded in the owner's name.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Recorded {
    pub decision: String,
    pub text: String,
    pub role: String,
    pub recorded_at: i64,
    #[serde(default)]
    pub retracted: bool,
}

/// A ticket in flight.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Running {
    pub ticket: String,
    pub title: String,
    pub step: String,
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
    use crate::fixtures::Fake;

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
    }
}
