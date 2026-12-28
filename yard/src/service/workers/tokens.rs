//! Worker tokens: reading a host's token file from the config, checking it
//! as yardd starts, saying whether a host's issued token is missing,
//! expiring or expired, finding a live token in the store and comparing
//! tokens in constant time. Edit this to change what makes a token usable or
//! what is said of its state; how `register` proves one is in `register.rs`.

use std::path::Path;

use crate::config::Config;
use crate::store::{REVIEW_WORKER, Store, StoreError};

/// The shortest worker token yardd accepts, after trimming.
pub(crate) const MIN_TOKEN: usize = 32;

/// The token in the file `path`, trimmed, or why it cannot be used.
pub(crate) fn expected_token(path: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("worker token file {}: {e}", path.display()))?;
    let token = text.trim();
    if token.len() < MIN_TOKEN {
        return Err(format!(
            "worker token file {} holds {} bytes; a token needs at least {MIN_TOKEN}",
            path.display(),
            token.len()
        ));
    }
    Ok(token.to_string())
}

/// Check the worker token file of each host that has no `worker:<host>` row
/// in `store`, as yardd starts: once a row exists the file is not read for
/// that host again (identities.md, amendment 2026-12-06). A missing file is
/// no error: its host registers with a token `yard token issue` gave it.
pub(crate) fn check_tokens(config: &Config, store: &Store) -> Result<(), String> {
    for (name, host) in &config.hosts {
        let issued = store
            .tokens_of(&format!("worker:{name}"))
            .map_err(|e| format!("host {name}: reading the store: {e}"))?;
        if let Some(path) = &host.worker_token
            && issued.is_empty()
            && path.exists()
        {
            expected_token(path).map_err(|e| format!("host {name}: {e}"))?;
        }
    }
    Ok(())
}

/// The days left at which a worker token is shown as expiring and the
/// worker rotates it.
pub(crate) const WARN_DAYS: i64 = 7;

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// What `yard status`, `yard doctor` and the console say of a lane host's
/// worker token. `None` from [`token_state`] is a token issued with more
/// than [`WARN_DAYS`] left.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TokenState {
    /// No `worker:<host>` row: the worker registers with the file, if
    /// yardd's host holds one.
    NotIssued,
    /// The live token expiring last has `days` whole days left. A
    /// replacement not yet used does not count.
    ExpiresSoon { days: i64 },
    /// Rows, none of them live.
    Expired,
}

/// The state of `host`'s worker token, or `None` when nothing needs saying.
pub(crate) fn token_state(store: &Store, host: &str) -> Result<Option<TokenState>, StoreError> {
    let rows = store.tokens_of(&format!("worker:{host}"))?;
    if rows.is_empty() {
        return Ok(Some(TokenState::NotIssued));
    }
    let now = store.now();
    // A replacement no one has used yet is not what the worker holds: its
    // reply may be lost or its `.next` unwritten, and the token the worker
    // does hold says when it stops working. When that one is dead the host
    // is expired, however many days the unused replacement has.
    let live: Vec<_> = rows
        .iter()
        .filter(|row| row.live(now))
        .filter(|row| row.replaces.is_none() || row.last_used_at.is_some())
        .collect();
    if live.is_empty() {
        return Ok(Some(TokenState::Expired));
    }
    if live.iter().any(|row| row.expires_at.is_none()) {
        return Ok(None);
    }
    let last = live
        .iter()
        .filter_map(|row| row.expires_at)
        .map(|at| at.0)
        .max()
        .unwrap_or(now.0);
    let days = (last - now.0) / DAY_MS;
    Ok((days < WARN_DAYS).then_some(TokenState::ExpiresSoon { days }))
}

impl TokenState {
    /// The line for `host`, as `yard status` and `yard doctor` print it.
    pub(crate) fn line(self, host: &str) -> String {
        match self {
            TokenState::NotIssued => "worker token not issued: its pushes are refused".to_string(),
            TokenState::ExpiresSoon { days } => format!("worker token expires in {days} days"),
            TokenState::Expired => format!(
                "worker token expired: issue a new one with `yard token issue --identity \
                 worker:{host}` and write it to the worker's `token_file`"
            ),
        }
    }

    /// The `worker_token` value of `GET /api/system` and `yard status`.
    pub(crate) fn json(state: Option<TokenState>) -> serde_json::Value {
        match state {
            None => serde_json::Value::Null,
            Some(TokenState::NotIssued) => serde_json::json!({"state": "not_issued"}),
            Some(TokenState::ExpiresSoon { days }) => {
                serde_json::json!({"state": "expires_soon", "days": days})
            }
            Some(TokenState::Expired) => serde_json::json!({"state": "expired"}),
        }
    }
}

/// The live token of `identity` whose hash is `hash`, if the store holds
/// one: not revoked, not expired, and for the review worker of review
/// scope.
pub(super) fn token_live(
    store: &Store,
    hash: &str,
    identity: &str,
) -> Result<Option<crate::store::Token>, StoreError> {
    let now = store.now();
    Ok(store.token_by_hash(hash)?.filter(|row| {
        row.live(now)
            && row.identity == identity
            && (identity != REVIEW_WORKER || row.scope["review"] == true)
    }))
}

/// Whether two byte strings are equal, in time that depends only on their
/// lengths.
pub(super) fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}
