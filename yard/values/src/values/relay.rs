//! Immutable role CLI relay route; no transport or execution.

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
