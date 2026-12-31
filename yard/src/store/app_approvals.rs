//! Apps waiting for the owner to approve them in a browser, and approvals
//! waiting to be collected (`docs/design/identities.md`, section 4). A row
//! past its `expires_at` is dead. A dead request is kept, so that its
//! challenge is never started again.
//!
//! Edit it for: what the store keeps of an app's approval.

use rusqlite::{OptionalExtension, params};

use super::{Store, StoreError};
use crate::values::ids::Timestamp;

/// Requests that may wait for approval at once.
pub(crate) const MAX_APP_REQUESTS: i64 = 64;

/// What [`Store::start_app_request`] came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppStarted {
    Done,
    /// A request with this challenge already waits; its end does not move.
    Waiting,
    /// A request with this challenge was approved or ran out.
    Over,
    /// [`MAX_APP_REQUESTS`] already wait.
    Full,
}

/// An approval taken by its code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AppApproval {
    /// The app's challenge.
    pub(crate) challenge: String,
    /// The passkey that approved.
    pub(crate) credential: i64,
}

impl Store {
    /// Keep a request until `expires_at`, unless its challenge was ever
    /// started before.
    pub(crate) fn start_app_request(
        &self,
        challenge: &str,
        name: &str,
        expires_at: Timestamp,
    ) -> Result<AppStarted, StoreError> {
        self.joined(|| {
            let now = self.now().0;
            let same: Option<i64> = self
                .conn
                .query_row(
                    "SELECT expires_at FROM app_requests WHERE challenge = ?1",
                    [challenge],
                    |row| row.get(0),
                )
                .optional()?;
            if let Some(ends) = same {
                return Ok(if ends > now {
                    AppStarted::Waiting
                } else {
                    AppStarted::Over
                });
            }
            let waiting: i64 = self.conn.query_row(
                "SELECT count(*) FROM app_requests WHERE expires_at > ?1",
                [now],
                |row| row.get(0),
            )?;
            if waiting >= MAX_APP_REQUESTS {
                return Ok(AppStarted::Full);
            }
            self.conn.execute(
                "INSERT INTO app_requests (challenge, name, expires_at) VALUES (?1, ?2, ?3)",
                params![challenge, name, expires_at.0],
            )?;
            Ok(AppStarted::Done)
        })
    }

    /// When the waiting request with this challenge and name ends.
    pub(crate) fn app_request(
        &self,
        challenge: &str,
        name: &str,
    ) -> Result<Option<Timestamp>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT expires_at FROM app_requests
                 WHERE challenge = ?1 AND name = ?2 AND expires_at > ?3",
                params![challenge, name, self.now().0],
                |row| row.get(0).map(Timestamp),
            )
            .optional()?)
    }

    /// End the waiting request and keep its approval under `code_hash`, good
    /// for `life_ms` or until the request's end, whichever is first. Answers
    /// the code's end, or `None` when no such request waits.
    pub(crate) fn approve_app_request(
        &self,
        challenge: &str,
        name: &str,
        code_hash: &str,
        credential: i64,
        life_ms: i64,
    ) -> Result<Option<Timestamp>, StoreError> {
        self.joined(|| {
            let now = self.now().0;
            let ends: Option<i64> = self
                .conn
                .query_row(
                    "SELECT expires_at FROM app_requests
                     WHERE challenge = ?1 AND name = ?2 AND expires_at > ?3",
                    params![challenge, name, now],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(ends) = ends else {
                return Ok(None);
            };
            self.conn.execute(
                "UPDATE app_requests SET expires_at = ?2 WHERE challenge = ?1",
                params![challenge, now],
            )?;
            let expires = ends.min(now + life_ms);
            self.conn
                .execute("DELETE FROM app_approvals WHERE expires_at <= ?1", [now])?;
            self.conn.execute(
                "INSERT INTO app_approvals (code_hash, challenge, credential_id, name, expires_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![code_hash, challenge, credential, name, expires],
            )?;
            Ok(Some(Timestamp(expires)))
        })
    }

    /// Use up the code with this hash, and answer its approval if it was
    /// still live and its passkey is not revoked.
    pub(crate) fn take_app_approval(
        &self,
        code_hash: &str,
    ) -> Result<Option<AppApproval>, StoreError> {
        self.joined(|| {
            let taken: Option<(AppApproval, i64)> = self
                .conn
                .query_row(
                    "DELETE FROM app_approvals WHERE code_hash = ?1
                     RETURNING challenge, credential_id, expires_at",
                    [code_hash],
                    |row| {
                        let approval = AppApproval {
                            challenge: row.get(0)?,
                            credential: row.get(1)?,
                        };
                        Ok((approval, row.get(2)?))
                    },
                )
                .optional()?;
            let Some((approval, expires)) = taken else {
                return Ok(None);
            };
            let live = expires > self.now().0
                && self
                    .owner_credentials()?
                    .iter()
                    .any(|credential| credential.id == approval.credential);
            Ok(live.then_some(approval))
        })
    }
}
