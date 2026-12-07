//! `GET /api/system`: the parts Home's status line reads.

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
    }
}
