//! Route assertions for a role CLI relay. The worker supplies its host from
//! the authenticated connection, never from this payload.

use serde::{Deserialize, Serialize};

/// The immutable route chosen by yardd, installed in the account runner before
/// a job starts. Internal only: account details are not public machine labels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayRoute {
    pub role: String,
    pub activation: i64,
    pub key: String,
    pub host: String,
    pub generation: i64,
    pub uid: u32,
    pub account: String,
    pub runner: String,
    pub mapping_revision: String,
}

/// The request contains a secret token. Debugging a protocol frame must not
/// print it (or uploaded file contents).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelayCommand {
    pub route: RelayRoute,
    pub peer_uid: u32,
    pub request: String,
}

impl std::fmt::Debug for RelayCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RelayCommand")
            .field("route", &self.route)
            .field("peer_uid", &self.peer_uid)
            .field("request", &"<redacted>")
            .finish()
    }
}
