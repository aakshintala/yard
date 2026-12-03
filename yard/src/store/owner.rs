//! The owner's passkeys: enrolment codes, credentials and the challenges a
//! write is signed over. The store keeps what the WebAuthn library gives it
//! as text and never reads inside it.

use rusqlite::{OptionalExtension, params};
use serde::Serialize;

use super::{Store, StoreError};
use crate::types::Timestamp;

/// Challenges that may wait for their assertion at once.
pub const MAX_CHALLENGES: i64 = 64;

/// A registered passkey.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OwnerCredential {
    pub id: i64,
    pub credential_id: String,
    /// The credential as the WebAuthn library serializes it.
    #[serde(skip)]
    pub passkey: String,
    /// The highest signature counter an accepted assertion carried.
    pub sign_count: u32,
    pub label: String,
    pub created_at: Timestamp,
    pub last_used_at: Option<Timestamp>,
}

/// What [`Store::consume_challenge`] came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consumed {
    /// The challenge is used up and the passkey's use is recorded.
    Done,
    /// The challenge is unknown, expired or already used.
    Gone,
    /// The passkey is revoked, or its counter did not go up. The challenge
    /// stays.
    Refused,
}

/// A challenge waiting for its assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    pub action_hash: String,
    pub state: String,
}

impl Store {
    fn audit_owner(
        &self,
        conn: &rusqlite::Connection,
        actor: &str,
        action: &str,
        subject: &str,
    ) -> rusqlite::Result<()> {
        conn.execute(
            "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
            params![actor, action, subject, self.now().0],
        )?;
        Ok(())
    }

    /// Record an enrolment code by its hash, with its audit row.
    pub fn new_enrolment(
        &self,
        code_hash: &str,
        label: &str,
        expires_at: Timestamp,
        actor: &str,
    ) -> Result<(), StoreError> {
        let tx = self.transaction()?;
        tx.execute(
            "INSERT INTO owner_enrolments (code_hash, label, expires_at) VALUES (?1, ?2, ?3)",
            params![code_hash, label, expires_at.0],
        )?;
        self.audit_owner(&tx, actor, "owner.enroll", &format!("passkey {label}"))?;
        tx.commit()?;
        Ok(())
    }

    /// Keep the registration state of a code that is unused and not expired.
    /// Returns the code's label, or `None` when the code is not live.
    pub fn begin_enrolment(
        &self,
        code_hash: &str,
        state: &str,
    ) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "UPDATE owner_enrolments SET state = ?2
                 WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?3
                 RETURNING label",
                params![code_hash, state, self.now().0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The label of a live code: unused and not expired.
    pub fn live_enrolment(&self, code_hash: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT label FROM owner_enrolments
                 WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
                params![code_hash, self.now().0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The registration state kept for a live code.
    pub fn enrolment_state(&self, code_hash: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT state FROM owner_enrolments
                 WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
                params![code_hash, self.now().0],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten())
    }

    /// Mark the code used and store the credential, in one transaction. Only
    /// the call whose update changed the row stores a credential; any other
    /// gets `None`.
    pub fn finish_enrolment(
        &self,
        code_hash: &str,
        credential_id: &str,
        passkey: &str,
        sign_count: u32,
    ) -> Result<Option<OwnerCredential>, StoreError> {
        let tx = self.transaction()?;
        let now = self.now();
        let label: Option<String> = tx
            .query_row(
                "UPDATE owner_enrolments SET used_at = ?2, state = NULL
                 WHERE code_hash = ?1 AND used_at IS NULL AND expires_at > ?2
                 RETURNING label",
                params![code_hash, now.0],
                |row| row.get(0),
            )
            .optional()?;
        let Some(label) = label else {
            return Ok(None);
        };
        let id: i64 = tx.query_row(
            "INSERT INTO owner_credentials
                 (credential_id, passkey, sign_count, label, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5) RETURNING id",
            params![credential_id, passkey, sign_count, label, now.0],
            |row| row.get(0),
        )?;
        self.audit_owner(
            &tx,
            "owner",
            "owner.enrolled",
            &format!("passkey {id} {label}"),
        )?;
        tx.commit()?;
        Ok(Some(OwnerCredential {
            id,
            credential_id: credential_id.to_string(),
            passkey: passkey.to_string(),
            sign_count,
            label,
            created_at: now,
            last_used_at: None,
        }))
    }

    /// Every passkey that is not revoked, oldest first.
    pub fn owner_credentials(&self) -> Result<Vec<OwnerCredential>, StoreError> {
        let mut statement = self.conn.prepare(
            "SELECT id, credential_id, passkey, label, created_at, last_used_at, sign_count
             FROM owner_credentials WHERE revoked_at IS NULL ORDER BY id",
        )?;
        let credentials = statement
            .query_map([], |row| {
                Ok(OwnerCredential {
                    id: row.get(0)?,
                    credential_id: row.get(1)?,
                    passkey: row.get(2)?,
                    label: row.get(3)?,
                    created_at: Timestamp(row.get(4)?),
                    last_used_at: row.get::<_, Option<i64>>(5)?.map(Timestamp),
                    sign_count: row.get(6)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(credentials)
    }

    /// Revoke passkey `id`, with its audit row. False when it is not live.
    pub fn revoke_owner_credential(&self, id: i64, actor: &str) -> Result<bool, StoreError> {
        let tx = self.transaction()?;
        let changed = tx.execute(
            "UPDATE owner_credentials SET revoked_at = ?2 WHERE id = ?1 AND revoked_at IS NULL",
            params![id, self.now().0],
        )?;
        if changed == 1 {
            self.audit_owner(&tx, actor, "owner.revoke", &format!("passkey {id}"))?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Store a challenge, after dropping the expired ones. False, storing
    /// nothing, when [`MAX_CHALLENGES`] already wait.
    pub fn new_challenge(
        &self,
        challenge: &str,
        action_hash: &str,
        state: &str,
        expires_at: Timestamp,
    ) -> Result<bool, StoreError> {
        let tx = self.transaction()?;
        tx.execute(
            "DELETE FROM webauthn_challenges WHERE expires_at <= ?1",
            [self.now().0],
        )?;
        let waiting: i64 = tx.query_row("SELECT count(*) FROM webauthn_challenges", [], |row| {
            row.get(0)
        })?;
        if waiting >= MAX_CHALLENGES {
            tx.commit()?;
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO webauthn_challenges (challenge, action_hash, state, expires_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![challenge, action_hash, state, expires_at.0],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// A challenge that has not expired.
    pub fn challenge(&self, challenge: &str) -> Result<Option<Challenge>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT action_hash, state FROM webauthn_challenges
                 WHERE challenge = ?1 AND expires_at > ?2",
                params![challenge, self.now().0],
                |row| {
                    Ok(Challenge {
                        action_hash: row.get(0)?,
                        state: row.get(1)?,
                    })
                },
            )
            .optional()?)
    }

    /// Consume a challenge and record the use of passkey `credential`, whose
    /// serialized form is now `passkey` and whose assertion carried the
    /// signature counter `sign_count`, in one transaction. [`Consumed::Done`]
    /// for the one call whose delete removed the row while the passkey is
    /// live and its counter went up; a second submission of the same
    /// assertion changes nothing.
    ///
    /// The counter is checked here, against the stored one and under the
    /// write lock, so assertions over challenges issued together cannot be
    /// accepted out of counter order. An authenticator that keeps no counter
    /// sends 0 every time, which passes while the stored one is 0.
    pub fn consume_challenge(
        &self,
        challenge: &str,
        credential: i64,
        passkey: &str,
        sign_count: u32,
    ) -> Result<Consumed, StoreError> {
        let tx = self.transaction()?;
        let now = self.now();
        let deleted = tx.execute(
            "DELETE FROM webauthn_challenges WHERE challenge = ?1 AND expires_at > ?2",
            params![challenge, now.0],
        )?;
        if deleted != 1 {
            return Ok(Consumed::Gone);
        }
        let used = tx.execute(
            "UPDATE owner_credentials SET passkey = ?2, last_used_at = ?3, sign_count = ?4
             WHERE id = ?1 AND revoked_at IS NULL
               AND (?4 > sign_count OR (?4 = 0 AND sign_count = 0))",
            params![credential, passkey, now.0, sign_count],
        )?;
        if used != 1 {
            return Ok(Consumed::Refused);
        }
        tx.commit()?;
        Ok(Consumed::Done)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::store::testing::store;

    fn enrolled(store: &Store) -> OwnerCredential {
        store
            .new_enrolment("h", "phone", Timestamp(store.now().0 + 600_000), "admin")
            .unwrap();
        store
            .finish_enrolment("h", "cred", "{}", 0)
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_code_enrols_one_credential_and_only_while_it_is_live() {
        let (store, clock) = store();
        store
            .new_enrolment("h", "phone", Timestamp(2_000), "admin")
            .unwrap();
        assert_eq!(store.begin_enrolment("other", "s").unwrap(), None);
        assert_eq!(
            store.begin_enrolment("h", "s").unwrap().as_deref(),
            Some("phone")
        );
        assert_eq!(store.enrolment_state("h").unwrap().as_deref(), Some("s"));
        let credential = store
            .finish_enrolment("h", "cred", "{}", 0)
            .unwrap()
            .unwrap();
        assert_eq!(credential.label, "phone");
        assert_eq!(store.finish_enrolment("h", "again", "{}", 0).unwrap(), None);
        assert_eq!(store.live_enrolment("h").unwrap(), None);
        assert_eq!(store.owner_credentials().unwrap(), vec![credential]);

        store
            .new_enrolment("late", "mac", Timestamp(2_000), "admin")
            .unwrap();
        clock.advance(Duration::from_secs(1));
        assert_eq!(store.begin_enrolment("late", "s").unwrap(), None);
        assert_eq!(store.finish_enrolment("late", "c2", "{}", 0).unwrap(), None);
        assert_eq!(store.owner_credentials().unwrap().len(), 1);
    }

    #[test]
    fn a_challenge_is_consumed_once_and_not_after_it_expires() {
        let (store, clock) = store();
        let credential = enrolled(&store);
        assert!(
            store
                .new_challenge("c", "hash", "s", Timestamp(3_000))
                .unwrap()
        );
        assert_eq!(
            store.challenge("c").unwrap().unwrap().action_hash,
            "hash".to_string()
        );
        assert_eq!(
            store
                .consume_challenge("c", credential.id, "{\"n\":1}", 0)
                .unwrap(),
            Consumed::Done
        );
        assert_eq!(
            store
                .consume_challenge("c", credential.id, "{}", 0)
                .unwrap(),
            Consumed::Gone
        );
        let now = store.owner_credentials().unwrap().remove(0);
        assert_eq!(now.passkey, "{\"n\":1}");
        assert_eq!(now.last_used_at, Some(store.now()));

        assert!(
            store
                .new_challenge("d", "hash", "s", Timestamp(3_000))
                .unwrap()
        );
        clock.advance(Duration::from_secs(2));
        assert_eq!(store.challenge("d").unwrap(), None);
        assert_eq!(
            store
                .consume_challenge("d", credential.id, "{}", 0)
                .unwrap(),
            Consumed::Gone
        );
    }

    #[test]
    fn a_revoked_passkey_consumes_nothing_and_is_not_listed() {
        let (store, _clock) = store();
        let credential = enrolled(&store);
        assert!(
            store
                .new_challenge("c", "hash", "s", Timestamp(9_000))
                .unwrap()
        );
        assert!(
            store
                .revoke_owner_credential(credential.id, "admin")
                .unwrap()
        );
        assert!(
            !store
                .revoke_owner_credential(credential.id, "admin")
                .unwrap()
        );
        assert_eq!(
            store
                .consume_challenge("c", credential.id, "{}", 0)
                .unwrap(),
            Consumed::Refused
        );
        assert!(store.challenge("c").unwrap().is_some());
        assert!(store.owner_credentials().unwrap().is_empty());
    }

    #[test]
    fn a_counter_that_does_not_pass_the_stored_one_consumes_nothing() {
        let (store, _clock) = store();
        let credential = enrolled(&store);
        for name in ["a", "b", "c", "d"] {
            assert!(
                store
                    .new_challenge(name, "h", "s", Timestamp(9_000))
                    .unwrap()
            );
        }
        let consume = |challenge: &str, passkey: &str, count: u32| {
            store
                .consume_challenge(challenge, credential.id, passkey, count)
                .unwrap()
        };
        // No counter kept: 0 passes while the stored one is 0.
        assert_eq!(consume("a", "{\"n\":0}", 0), Consumed::Done);
        assert_eq!(consume("b", "{\"n\":6}", 6), Consumed::Done);
        // Lower, equal, and 0 after a counter was seen: each is refused,
        // keeps its challenge and leaves the credential as it was.
        for count in [5, 6, 0] {
            assert_eq!(consume("c", "{\"n\":-1}", count), Consumed::Refused);
            assert!(store.challenge("c").unwrap().is_some());
        }
        let now = store.owner_credentials().unwrap().remove(0);
        assert_eq!((now.sign_count, now.passkey.as_str()), (6, "{\"n\":6}"));
        assert_eq!(consume("c", "{\"n\":7}", 7), Consumed::Done);
        assert_eq!(store.owner_credentials().unwrap()[0].sign_count, 7);
    }

    #[test]
    fn a_store_from_before_sign_count_gets_it_from_each_stored_passkey() {
        let added = "202612030053_owner_sign_count";
        let before: Vec<(&str, &str)> = crate::store::MIGRATIONS
            .iter()
            .copied()
            .filter(|(name, _)| *name != added)
            .collect();
        assert_eq!(before.len() + 1, crate::store::MIGRATIONS.len());
        let (store, _clock) = store();
        let old = Store {
            conn: rusqlite::Connection::open_in_memory().unwrap(),
            clock: store.clock.clone(),
            ending: Default::default(),
        };
        old.migrate_with(&before).unwrap();
        old.conn
            .execute_batch(
                "INSERT INTO owner_credentials (credential_id, passkey, label, created_at)
                 VALUES ('a', '{\"cred\":{\"counter\":9}}', 'phone', 1), ('b', '{}', 'mac', 1);",
            )
            .unwrap();
        old.migrate().unwrap();
        let counts: Vec<u32> = old
            .owner_credentials()
            .unwrap()
            .iter()
            .map(|credential| credential.sign_count)
            .collect();
        assert_eq!(counts, [9, 0]);
    }

    #[test]
    fn challenges_are_capped_and_expired_ones_make_room() {
        let (store, clock) = store();
        for n in 0..MAX_CHALLENGES {
            let name = format!("c{n}");
            assert!(
                store
                    .new_challenge(&name, "h", "s", Timestamp(2_000))
                    .unwrap()
            );
        }
        assert!(
            !store
                .new_challenge("over", "h", "s", Timestamp(2_000))
                .unwrap()
        );
        clock.advance(Duration::from_secs(1));
        assert!(
            store
                .new_challenge("over", "h", "s", Timestamp(9_000))
                .unwrap()
        );
    }
}
