//! Route assertions for a role CLI relay. The worker supplies its host from
//! the authenticated connection, never from this payload.

use serde::{Deserialize, Serialize};

pub use crate::values::relay::RelayRoute;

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
