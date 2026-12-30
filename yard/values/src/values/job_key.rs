//! Pure parsing of persisted worker job keys.

use super::runner::JobKind;

/// The ticket a job key names: `t-<n>` from `t-<n>-<kind>-...`.
pub fn key_ticket(key: &str) -> Option<&str> {
    let rest = key.strip_prefix("t-")?;
    let digits = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    (digits > 0).then(|| &key[..2 + digits])
}

/// The job kind a store key names: `<kind>` from `t-<n>-<kind>-<ts>-<id>`.
pub fn key_kind(key: &str) -> Option<JobKind> {
    let ticket = key_ticket(key)?;
    let rest = key[ticket.len()..].strip_prefix('-')?;
    let (rest, id) = rest.rsplit_once('-')?;
    let (kind, at) = rest.rsplit_once('-')?;
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if !digits(id) || !digits(at) {
        return None;
    }
    serde_json::from_value(serde_json::Value::String(kind.to_string())).ok()
}
