//! Tokens and the audit record. The store sees a token's hash only: it never
//! receives, keeps or returns the token itself.
//!
//! Holds: Tokens (hash only, never the token), revoke, the conditional rotate,
//! the append-only `audit` record.
//!
//! Edit it for: Token storage.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use serde_json::Value;

use super::commitments::YARDD;
use super::{Store, StoreError};
use crate::values::authority::BARE_TOKEN_ROLES;
use crate::values::ids::{TicketId, Timestamp};

mod relay;

/// A token's row, without its hash.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Token {
    pub id: i64,
    pub identity: String,
    pub scope: Value,
    pub bind_uid: Option<u32>,
    pub ticket: Option<TicketId>,
    pub claim_gen: Option<i64>,
    pub(crate) created_at: Timestamp,
    pub(crate) expires_at: Option<Timestamp>,
    pub(crate) revoked_at: Option<Timestamp>,
    pub revoked_by: Option<String>,
    pub(crate) last_used_at: Option<Timestamp>,
    pub(crate) last_used_from: Option<String>,
    /// The token this one replaces: set by a rotate, and live until this one
    /// is first used.
    pub replaces: Option<i64>,
    /// The activation the token was issued for, while it runs (section 7
    /// of `docs/design/roles.md`); `None` for every other token.
    pub(crate) activation_id: Option<i64>,
}

impl Token {
    /// Not revoked, and not past its expiry at `now`.
    pub(crate) fn live(&self, now: Timestamp) -> bool {
        self.revoked_at.is_none() && self.expires_at.is_none_or(|expires| now.0 < expires.0)
    }
}

/// A token to insert: everything but the times the store sets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewToken {
    pub identity: String,
    /// SHA-256 of the token, as lowercase hex.
    pub hash: String,
    pub scope: Value,
    pub bind_uid: Option<u32>,
    pub ticket: Option<TicketId>,
    pub claim_gen: Option<i64>,
    pub expires_at: Option<Timestamp>,
}

/// Which live tokens a revoke ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Revoke<'a> {
    Id(i64),
    Identity(&'a str),
    All,
}

const COLUMNS: &str = "id, identity, scope, bind_uid, ticket_id, claim_gen, created_at, \
     expires_at, revoked_at, revoked_by, last_used_at, last_used_from, replaces, activation_id";

fn token_from(row: &Row<'_>) -> rusqlite::Result<Token> {
    let scope: String = row.get(2)?;
    let scope = serde_json::from_str(&scope).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(error))
    })?;
    let time = |index| -> rusqlite::Result<Option<Timestamp>> {
        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
    };
    Ok(Token {
        id: row.get(0)?,
        identity: row.get(1)?,
        scope,
        bind_uid: row.get(3)?,
        ticket: row.get::<_, Option<i64>>(4)?.map(TicketId),
        claim_gen: row.get(5)?,
        created_at: Timestamp(row.get(6)?),
        expires_at: time(7)?,
        revoked_at: time(8)?,
        revoked_by: row.get(9)?,
        last_used_at: time(10)?,
        last_used_from: row.get(11)?,
        replaces: row.get(12)?,
        activation_id: row.get(13)?,
    })
}

/// Whether two digests are equal, in time that depends on their length only.
fn same_digest(stored: &str, presented: &str) -> bool {
    let (a, b) = (stored.as_bytes(), presented.as_bytes());
    let mut differ = u8::from(a.len() != b.len());
    for (x, y) in a.iter().zip(b) {
        differ |= std::hint::black_box(x ^ y);
    }
    differ == 0
}

fn audit(
    conn: &Connection,
    actor: &str,
    action: &str,
    subject: &str,
    at: Timestamp,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO audit (actor, action, subject, at) VALUES (?1, ?2, ?3, ?4)",
        params![actor, action, subject, at.0],
    )?;
    Ok(())
}

/// Revoke the token that token `id`, of `identity`, replaces, if it is still
/// unrevoked, with its audit row.
fn revoke_replaced(
    conn: &Connection,
    id: i64,
    identity: &str,
    now: Timestamp,
) -> rusqlite::Result<()> {
    // Records carry a role's bare name (D-55-1).
    let identity = identity.strip_prefix("role:").unwrap_or(identity);
    let replaced = conn
        .query_row(
            &format!(
                "UPDATE tokens SET revoked_at = ?2, revoked_by = ?3
                 WHERE id = (SELECT replaces FROM tokens WHERE id = ?1)
                   AND revoked_at IS NULL
                 RETURNING {COLUMNS}"
            ),
            params![id, now.0, identity],
            token_from,
        )
        .optional()?;
    if let Some(old) = replaced {
        audit(conn, identity, "token.revoke", &subject(&old), now)?;
    }
    Ok(())
}

/// SQL true when a row of `tokens` is not a lane token, or is one whose
/// claim lives: `claims` holds a live claim on its ticket with its `gen`.
/// `now` is the parameter holding the time. A lane token needs no revocation
/// when its lane ends: a release, a close, a lapsed lease or a new claim,
/// which always takes a new `gen`, ends it.
fn claim_lives(now: &str) -> String {
    format!(
        "(tokens.claim_gen IS NULL OR EXISTS (
             SELECT 1 FROM claims
             WHERE claims.ticket_id = tokens.ticket_id AND claims.gen = tokens.claim_gen
               AND claims.expires_at > {now}))"
    )
}

fn subject(token: &Token) -> String {
    format!("token {} {}", token.id, token.identity)
}

impl Store {
    fn insert_token(
        &self,
        conn: &Connection,
        new: &NewToken,
        replaces: Option<i64>,
    ) -> Result<Token, StoreError> {
        let id: i64 = conn.query_row(
            "INSERT INTO tokens (identity, hash, scope, bind_uid, ticket_id, claim_gen,
                                 created_at, expires_at, replaces)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) RETURNING id",
            params![
                new.identity,
                new.hash,
                new.scope.to_string(),
                new.bind_uid,
                new.ticket.map(|ticket| ticket.0),
                new.claim_gen,
                self.now().0,
                new.expires_at.map(|at| at.0),
                replaces,
            ],
            |row| row.get(0),
        )?;
        Ok(conn.query_row(
            &format!("SELECT {COLUMNS} FROM tokens WHERE id = ?1"),
            [id],
            token_from,
        )?)
    }

    /// Insert a token and its `token.issue` audit row, in one transaction.
    pub fn issue_token(&self, new: &NewToken, actor: &str) -> Result<Token, StoreError> {
        let tx = self.transaction()?;
        let token = self.insert_token(&tx, new, None)?;
        audit(&tx, actor, "token.issue", &subject(&token), self.now())?;
        tx.commit()?;
        Ok(token)
    }

    /// Insert a lane token for `new.ticket` under claim generation
    /// `new.claim_gen`, with its audit row, only if in the same transaction
    /// that claim is still live and the ticket is not parked `stopped`.
    /// `None` otherwise, with nothing written. A stop parks the ticket and
    /// revokes its tokens in one transaction (D-159-1), so an issue either
    /// sees the park and is refused, or commits first and is revoked by it:
    /// no token is valid after a stop.
    pub(crate) fn issue_lane_token_unless_stopped(
        &self,
        new: &NewToken,
        actor: &str,
    ) -> Result<Option<Token>, StoreError> {
        let (Some(ticket), Some(generation)) = (new.ticket, new.claim_gen) else {
            return Ok(None);
        };
        let tx = self.transaction()?;
        let stopped = self
            .parks()?
            .iter()
            .any(|park| park.ticket == ticket && park.reason == "stopped");
        if stopped || self.live_claim_gen(ticket)? != Some(generation) {
            return Ok(None);
        }
        let token = self.insert_token(&tx, new, None)?;
        audit(&tx, actor, "token.issue", &subject(&token), self.now())?;
        tx.commit()?;
        Ok(Some(token))
    }

    /// Insert the token of a running activation: identity `role:<role>`,
    /// bound to the activation by `tokens.activation_id`. It is valid only
    /// while that activation is `running` ([`Store::token_used`]) and is
    /// revoked when it ends (roles.md section 7). It is accepted from any uid
    /// and over the network; [`Store::issue_activation_token_for`] binds one.
    pub fn issue_activation_token(
        &self,
        activation: i64,
        role: &str,
        hash: &str,
        expires_at: Timestamp,
    ) -> Result<Token, StoreError> {
        self.issue_activation_token_for(activation, role, hash, expires_at, None)
    }

    /// [`Store::issue_activation_token`] for a session that runs in its role's
    /// own account: with `account`, that account's uid, the token is accepted
    /// from that uid over the local socket only, and never over the network
    /// (identities.md section 3, A Unix user per role).
    pub(crate) fn issue_activation_token_for(
        &self,
        activation: i64,
        role: &str,
        hash: &str,
        expires_at: Timestamp,
        account: Option<u32>,
    ) -> Result<Token, StoreError> {
        let tx = self.transaction()?;
        let new = NewToken {
            identity: format!("role:{role}"),
            hash: hash.to_string(),
            scope: serde_json::json!({}),
            bind_uid: account,
            ticket: None,
            claim_gen: None,
            expires_at: Some(expires_at),
        };
        let token = self.insert_token(&tx, &new, None)?;
        tx.execute(
            "UPDATE tokens SET activation_id = ?2 WHERE id = ?1",
            params![token.id, activation],
        )?;
        audit(&tx, YARDD, "token.issue", &subject(&token), self.now())?;
        tx.commit()?;
        Ok(token)
    }

    /// Insert the token of the `--slot` helper job `key`: identity
    /// `helper:<key>`, scope `{"job": <key>}`. Bound to `activation` like
    /// that one's own token, it is valid only while the activation runs; a
    /// kept helper outlives its activation, so its token is bound to none.
    /// Either is revoked when the job ends ([`Store::finish_helper`]). It
    /// runs `yard slot` for that job and nothing else (harness.md section 1).
    pub(crate) fn issue_helper_token(
        &self,
        activation: Option<i64>,
        key: &str,
        hash: &str,
        expires_at: Timestamp,
    ) -> Result<Token, StoreError> {
        let tx = self.join()?;
        let new = NewToken {
            identity: format!("helper:{key}"),
            hash: hash.to_string(),
            scope: serde_json::json!({ "job": key }),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: Some(expires_at),
        };
        let token = self.insert_token(&self.conn, &new, None)?;
        self.conn.execute(
            "UPDATE tokens SET activation_id = ?2 WHERE id = ?1",
            params![token.id, activation],
        )?;
        audit(
            &self.conn,
            YARDD,
            "token.issue",
            &subject(&token),
            self.now(),
        )?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(token)
    }

    /// Revoke the live tokens of helper job `key`, each with a
    /// `token.revoke` audit row. For the caller's transaction.
    pub(super) fn revoke_helper_tokens(&self, key: &str) -> Result<(), StoreError> {
        let now = self.now();
        let mut statement = self.conn.prepare(&format!(
            "UPDATE tokens SET revoked_at = ?2, revoked_by = ?3
             WHERE identity = ?1 AND revoked_at IS NULL
             RETURNING {COLUMNS}"
        ))?;
        let revoked: Vec<Token> = statement
            .query_map(params![format!("helper:{key}"), now.0, YARDD], token_from)?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for token in &revoked {
            audit(&self.conn, YARDD, "token.revoke", &subject(token), now)?;
        }
        Ok(())
    }

    /// Revoke the live tokens of activation `activation`, each with a
    /// `token.revoke` audit row. For the caller's transaction.
    pub(super) fn revoke_activation_tokens(&self, activation: i64) -> Result<(), StoreError> {
        let now = self.now();
        let mut statement = self.conn.prepare(&format!(
            "UPDATE tokens SET revoked_at = ?2, revoked_by = ?3
             WHERE activation_id = ?1 AND revoked_at IS NULL
             RETURNING {COLUMNS}"
        ))?;
        let revoked: Vec<Token> = statement
            .query_map(params![activation, now.0, YARDD], token_from)?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for token in &revoked {
            audit(&self.conn, YARDD, "token.revoke", &subject(token), now)?;
        }
        Ok(())
    }

    /// The token whose hash is `hash`, live or not. The index finds the
    /// row; the stored digest is then compared with `hash` in constant time,
    /// so the answer does not depend on how much of the digest matched.
    pub fn token_by_hash(&self, hash: &str) -> Result<Option<Token>, StoreError> {
        let found = self
            .conn
            .query_row(
                &format!("SELECT {COLUMNS}, hash FROM tokens WHERE hash = ?1"),
                [hash],
                |row| Ok((token_from(row)?, row.get::<_, String>(14)?)),
            )
            .optional()?;
        Ok(found
            .filter(|(_, stored)| same_digest(stored, hash))
            .map(|(token, _)| token))
    }

    /// The identity of token `id` if its expiry, claim and activation still
    /// permit use. Unlike `token_used`, this validates without any mark or
    /// rotation, including for a worker's refused command during a deploy.
    pub(crate) fn usable_token_identity(&self, id: i64) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT identity FROM tokens WHERE id = ?1 AND revoked_at IS NULL
                 AND (expires_at IS NULL OR expires_at > ?2) AND {}
                 AND (activation_id IS NULL OR EXISTS (
                     SELECT 1 FROM activations WHERE activations.id = tokens.activation_id
                     AND activations.state = 'running'))",
                    claim_lives("?2")
                ),
                params![id, self.now().0],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// Record that token `id` was just used, from `from`, if it is still
    /// live, for a lane token its claim lives, and for an activation token the
    /// activation is `running`: `false`, and nothing recorded, when it is not.
    /// When `id`
    /// replaces a token that is still unrevoked, revoke that one in the same
    /// transaction, with a `token.revoke` audit row by `id`'s identity: a
    /// rotate completes on the new token's first use, or, for a first use
    /// while a deploy is not confirmed, once it is ([`Store::confirm_deploy`]):
    /// a restored store would not know the new token.
    pub fn token_used(&self, id: i64, from: &str) -> Result<bool, StoreError> {
        let tx = self.transaction()?;
        let now = self.now();
        // Reads and explicitly refused commands must not leave a token-use
        // mark in a store that an undo can replace. Worker traffic keeps
        // its existing deploy allowance, including held rotations.
        if super::deploys::unconfirmed(&tx)?.is_some() {
            match self.usable_token_identity(id)? {
                None => return Ok(false),
                Some(identity) if !identity.starts_with("worker:") => return Ok(true),
                Some(_) => {}
            }
        }
        let Some(identity) = tx
            .query_row(
                &format!(
                    "UPDATE tokens SET last_used_at = ?2, last_used_from = ?3
                     WHERE id = ?1 AND revoked_at IS NULL
                       AND (expires_at IS NULL OR expires_at > ?2) AND {}
                       AND (activation_id IS NULL OR EXISTS (
                            SELECT 1 FROM activations
                            WHERE activations.id = tokens.activation_id
                              AND activations.state = 'running'))
                     RETURNING identity",
                    claim_lives("?2")
                ),
                params![id, now.0, from],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        else {
            return Ok(false);
        };
        if super::deploys::unconfirmed(&tx)?.is_none() {
            revoke_replaced(&tx, id, &identity, now)?;
        }
        tx.commit()?;
        Ok(true)
    }

    /// Revoke each token whose replacement has been used, as that use would
    /// have. Runs in the caller's transaction.
    pub(super) fn finish_rotations(&self) -> Result<(), StoreError> {
        let used: Vec<(i64, String)> = self
            .conn
            .prepare(
                "SELECT new.id, new.identity FROM tokens new
                 JOIN tokens old ON old.id = new.replaces
                 WHERE new.last_used_at IS NOT NULL AND old.revoked_at IS NULL
                 ORDER BY new.id",
            )?
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (id, identity) in used {
            revoke_replaced(&self.conn, id, &identity, self.now())?;
        }
        Ok(())
    }

    /// Tests: end token `id`'s life now, as its expiry passing does, with no
    /// wait for the clock.
    #[cfg(test)]
    pub(crate) fn expire_now(&self, id: i64) -> Result<(), StoreError> {
        let past = self.now().0 - 1;
        self.conn.execute(
            "UPDATE tokens SET expires_at = ?2 WHERE id = ?1",
            params![id, past],
        )?;
        Ok(())
    }

    /// Every row of `identity`, live or not, oldest first.
    pub(crate) fn tokens_of(&self, identity: &str) -> Result<Vec<Token>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM tokens WHERE identity = ?1 ORDER BY id"
        ))?;
        let tokens = statement
            .query_map([identity], token_from)?
            .collect::<Result<_, _>>()?;
        Ok(tokens)
    }

    /// Every live token, oldest first. A lane token is live only while its
    /// claim lives.
    pub fn live_tokens(&self) -> Result<Vec<Token>, StoreError> {
        self.live_tokens_in(&self.conn)
    }

    /// Whether `role` has a live token bound to a uid other than `own`, so
    /// its sessions reach the socket as the role and not as `admin`.
    pub(crate) fn role_has_own_uid(&self, role: &str, own: u32) -> Result<bool, StoreError> {
        let identity = format!("role:{role}");
        Ok(self.live_tokens()?.iter().any(|token| {
            (token.identity == identity || token.identity == role)
                && token.bind_uid.is_some_and(|uid| uid != own)
        }))
    }

    /// [`Store::live_tokens`], with a `token.list` audit row in the same
    /// transaction.
    pub(crate) fn list_tokens(&self, actor: &str) -> Result<Vec<Token>, StoreError> {
        let tx = self.transaction()?;
        let tokens = self.live_tokens_in(&tx)?;
        if super::deploys::unconfirmed(&tx)?.is_none() {
            audit(&tx, actor, "token.list", "all tokens", self.now())?;
        }
        tx.commit()?;
        Ok(tokens)
    }

    fn live_tokens_in(&self, conn: &Connection) -> Result<Vec<Token>, StoreError> {
        let mut statement = conn.prepare(&format!(
            "SELECT {COLUMNS} FROM tokens
             WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1) AND {}
             ORDER BY id",
            claim_lives("?1")
        ))?;
        let tokens = statement
            .query_map([self.now().0], token_from)?
            .collect::<Result<_, _>>()?;
        Ok(tokens)
    }

    /// Revoke the live tokens `which` names, each with a `token.revoke` audit
    /// row, in one transaction. Returns the tokens revoked.
    pub fn revoke_tokens(&self, which: &Revoke<'_>, actor: &str) -> Result<Vec<Token>, StoreError> {
        let tx = self.join()?;
        let now = self.now();
        let (filter, value): (&str, Option<rusqlite::types::Value>) = match which {
            Revoke::Id(id) => ("AND id = ?3 AND ?4 IS NULL", Some((*id).into())),
            // An old team's row may carry the bare name (D-55-1): both
            // spellings name the one identity.
            Revoke::Identity(identity) => (
                "AND (identity = ?3 OR identity = ?4)",
                Some(identity.to_string().into()),
            ),
            Revoke::All => ("AND ?3 IS NULL AND ?4 IS NULL", None),
        };
        let legacy = match which {
            Revoke::Identity(identity) => match identity.strip_prefix("role:") {
                Some(role) => BARE_TOKEN_ROLES.contains(&role).then(|| role.to_string()),
                None => BARE_TOKEN_ROLES
                    .contains(identity)
                    .then(|| format!("role:{identity}")),
            },
            _ => None,
        };
        let mut statement = self.conn.prepare(&format!(
            "UPDATE tokens SET revoked_at = ?1, revoked_by = ?2
             WHERE revoked_at IS NULL AND (expires_at IS NULL OR expires_at > ?1) {filter}
             RETURNING {COLUMNS}"
        ))?;
        let revoked: Vec<Token> = statement
            .query_map(params![now.0, actor, value, legacy], token_from)?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for token in &revoked {
            audit(&self.conn, actor, "token.revoke", &subject(token), now)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(revoked)
    }

    /// Mint a lane token for `held`'s ticket: identity `lane:<ticket>`,
    /// bound to the `gen` of `holder`'s live claim, with a `token.issue`
    /// audit row by `yardd`, in one transaction (or the caller's). Fails with
    /// [`StoreError::ClaimLost`], and stores nothing, when `holder` has no
    /// live claim. `hash` is the token's SHA-256.
    pub fn issue_lane_token(
        &self,
        ticket: TicketId,
        holder: &str,
        hash: &str,
    ) -> Result<Token, StoreError> {
        self.issue_lane_token_scoped(ticket, holder, hash, Value::Object(Default::default()))
    }

    /// [`Store::issue_lane_token`] for the job started under `job`: the
    /// token's scope names it, and `yard job end` takes no other job's key
    /// from it.
    pub fn issue_job_token(
        &self,
        ticket: TicketId,
        holder: &str,
        hash: &str,
        job: &str,
    ) -> Result<Token, StoreError> {
        self.issue_lane_token_scoped(ticket, holder, hash, serde_json::json!({ "job": job }))
    }

    /// A reviewer job's token, minted as its launch goes out
    /// (`docs/design/pipeline.md`, section 2): identity `reviewer:<ticket>`,
    /// bound to the claim as a lane token is, its scope naming the job
    /// started under `job`. It permits `yard job end` on that one job and
    /// `yard slot run` for it, and nothing else, and dies when the job ends.
    pub fn issue_reviewer_token(
        &self,
        ticket: TicketId,
        holder: &str,
        hash: &str,
        job: &str,
    ) -> Result<Token, StoreError> {
        let scope = serde_json::json!({ "job": job });
        self.issue_claim_token(ticket, holder, hash, scope, &format!("reviewer:{ticket}"))
    }

    fn issue_lane_token_scoped(
        &self,
        ticket: TicketId,
        holder: &str,
        hash: &str,
        scope: Value,
    ) -> Result<Token, StoreError> {
        self.issue_claim_token(ticket, holder, hash, scope, &format!("lane:{ticket}"))
    }

    /// A token for `identity`, bound to the `gen` of `holder`'s live claim
    /// on `ticket`.
    fn issue_claim_token(
        &self,
        ticket: TicketId,
        holder: &str,
        hash: &str,
        scope: Value,
        identity: &str,
    ) -> Result<Token, StoreError> {
        let tx = self.join()?;
        let now = self.now();
        let generation: Option<i64> = self
            .conn
            .query_row(
                "SELECT gen FROM claims WHERE ticket_id = ?1 AND holder = ?2 AND expires_at > ?3",
                params![ticket.0, holder, now.0],
                |row| row.get(0),
            )
            .optional()?;
        let Some(generation) = generation else {
            return Err(StoreError::ClaimLost {
                ticket,
                holder: holder.to_string(),
            });
        };
        let new = NewToken {
            identity: identity.to_string(),
            hash: hash.to_string(),
            scope,
            bind_uid: None,
            ticket: Some(ticket),
            claim_gen: Some(generation),
            expires_at: None,
        };
        let token = self.insert_token(&self.conn, &new, None)?;
        audit(&self.conn, "yardd", "token.issue", &subject(&token), now)?;
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(token)
    }

    /// Revoke every unrevoked lane token of `ticket`, each with a
    /// `token.revoke` audit row by `actor`, in one transaction or the
    /// caller's: a stopped lane keeps its claim, and nothing it holds outlives
    /// the stop (D-159-1). Returns the tokens revoked.
    pub(crate) fn revoke_lane_tokens(
        &self,
        ticket: TicketId,
        actor: &str,
    ) -> Result<Vec<Token>, StoreError> {
        let tx = self.join()?;
        let now = self.now();
        let mut statement = self.conn.prepare(&format!(
            "UPDATE tokens SET revoked_at = ?2, revoked_by = ?3
             WHERE ticket_id = ?1 AND claim_gen IS NOT NULL AND revoked_at IS NULL
             RETURNING {COLUMNS}"
        ))?;
        let revoked: Vec<Token> = statement
            .query_map(params![ticket.0, now.0, actor], token_from)?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for token in &revoked {
            audit(&self.conn, actor, "token.revoke", &subject(token), now)?;
        }
        if let Some(tx) = tx {
            tx.commit()?;
        }
        Ok(revoked)
    }

    /// Insert `new` as the replacement for token `old`, in one transaction,
    /// with a `token.rotate` audit row. `old` stays live until `new` is first
    /// used ([`Store::token_used`]), so a lost reply loses nothing. An earlier
    /// replacement of `old` that was never used is revoked here: at most one
    /// unused replacement is live. `None` when `old` is already revoked.
    pub(crate) fn rotate_token(
        &self,
        old: i64,
        new: &NewToken,
        actor: &str,
    ) -> Result<Option<Token>, StoreError> {
        let tx = self.transaction()?;
        let now = self.now();
        let unrevoked: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM tokens WHERE id = ?1 AND revoked_at IS NULL)",
            [old],
            |row| row.get(0),
        )?;
        if !unrevoked {
            return Ok(None);
        }
        let mut statement = tx.prepare(&format!(
            "UPDATE tokens SET revoked_at = ?2, revoked_by = ?3
             WHERE replaces = ?1 AND revoked_at IS NULL AND last_used_at IS NULL
             RETURNING {COLUMNS}"
        ))?;
        let unused: Vec<Token> = statement
            .query_map(params![old, now.0, actor], token_from)?
            .collect::<Result<_, _>>()?;
        drop(statement);
        for token in &unused {
            audit(&tx, actor, "token.revoke", &subject(token), now)?;
        }
        let mut token = self.insert_token(&tx, new, Some(old))?;
        // The replacement belongs to the same activation, so its posts are
        // stamped and it ends with it (D-170-1, 1).
        tx.execute(
            "UPDATE tokens SET activation_id =
                 (SELECT activation_id FROM tokens WHERE id = ?1) WHERE id = ?2",
            params![old, token.id],
        )?;
        token.activation_id = tx.query_row(
            "SELECT activation_id FROM tokens WHERE id = ?1",
            [token.id],
            |row| row.get(0),
        )?;
        let what = format!("token {old} to {}", subject(&token));
        audit(&tx, actor, "token.rotate", &what, now)?;
        tx.commit()?;
        Ok(Some(token))
    }

    /// The audit record as `(actor, action, subject)`, oldest first.
    pub fn audit_rows(&self) -> Result<Vec<(String, String, String)>, StoreError> {
        let mut statement = self
            .conn
            .prepare("SELECT actor, action, subject FROM audit ORDER BY seq")?;
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;
    use serde_json::json;

    fn new(identity: &str, hash: &str) -> NewToken {
        NewToken {
            identity: identity.to_string(),
            hash: hash.to_string(),
            scope: json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        }
    }

    #[test]
    fn a_token_is_found_only_by_its_whole_digest() {
        let (store, _) = store();
        let issued = store
            .issue_token(&new("worker:mac", "abcdef"), "admin")
            .unwrap();
        assert_eq!(store.token_by_hash("abcdef").unwrap(), Some(issued));
        for other in ["abcdeg", "abcde", "abcdef0", "ABCDEF", ""] {
            assert_eq!(store.token_by_hash(other).unwrap(), None, "{other}");
        }
        assert!(same_digest("abcdef", "abcdef"));
        assert!(!same_digest("abcdef", "abcdeg"));
        assert!(!same_digest("abcdef", "abcde"));
    }

    #[test]
    fn revoke_by_identity_ends_only_that_identitys_live_tokens_and_audits_each() {
        let (store, _) = store();
        let a = store.issue_token(&new("surveyor", "h1"), "admin").unwrap();
        store.issue_token(&new("surveyor", "h2"), "admin").unwrap();
        let other = store.issue_token(&new("flywheel", "h3"), "admin").unwrap();
        store.revoke_tokens(&Revoke::Id(a.id), "admin").unwrap();

        let revoked = store
            .revoke_tokens(&Revoke::Identity("surveyor"), "admin")
            .unwrap();
        assert_eq!(revoked.len(), 1);
        assert_eq!(store.live_tokens().unwrap(), vec![other]);
        let actions: Vec<String> = store
            .audit_rows()
            .unwrap()
            .into_iter()
            .map(|(_, action, _)| action)
            .collect();
        assert_eq!(
            actions,
            [
                "token.issue",
                "token.issue",
                "token.issue",
                "token.revoke",
                "token.revoke"
            ]
        );
        assert!(store.conn.execute("DELETE FROM audit", []).is_err());
    }

    /// D-1708-1: the old team's rows carry the bare name, a newer one
    /// `role:<name>`; either spelling ends both.
    #[test]
    fn an_old_bare_name_token_is_revoked_by_either_spelling() {
        for spelling in ["surveyor", "role:surveyor"] {
            let (store, _) = store();
            store.issue_token(&new("surveyor", "h1"), "admin").unwrap();
            store
                .issue_token(&new("role:surveyor", "h2"), "admin")
                .unwrap();
            let which = Revoke::Identity(spelling);
            let revoked = store.revoke_tokens(&which, "admin").unwrap();
            assert_eq!(revoked.len(), 2, "{spelling}");
            assert!(store.live_tokens().unwrap().is_empty(), "{spelling}");
        }
    }

    #[test]
    fn revoke_ends_live_tokens_only_not_expired_ones() {
        let (store, clock) = store();
        let mut short = new("surveyor", "h1");
        short.expires_at = Some(store.now().plus(std::time::Duration::from_secs(1)));
        let expired = store.issue_token(&short, "admin").unwrap();
        let live = store.issue_token(&new("surveyor", "h2"), "admin").unwrap();
        clock.advance(std::time::Duration::from_secs(1));

        assert!(
            store
                .revoke_tokens(&Revoke::Id(expired.id), "admin")
                .unwrap()
                .is_empty()
        );
        let revoked = store
            .revoke_tokens(&Revoke::Identity("surveyor"), "admin")
            .unwrap();
        assert_eq!(revoked.len(), 1);
        assert_eq!(revoked[0].id, live.id);
        assert!(
            store
                .revoke_tokens(&Revoke::All, "admin")
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn listing_tokens_writes_an_audit_row() {
        let (store, _) = store();
        store.issue_token(&new("surveyor", "h1"), "admin").unwrap();
        assert_eq!(store.list_tokens("admin").unwrap().len(), 1);
        let rows = store.audit_rows().unwrap();
        assert_eq!(rows.last().unwrap().1, "token.list");
        assert_eq!(rows.last().unwrap().0, "admin");
    }

    #[test]
    fn a_first_use_while_a_deploy_is_unconfirmed_revokes_the_old_token_once_confirmed() {
        let (store, _) = store();
        let old = store
            .issue_token(&new("worker:mac", "h1"), "admin")
            .unwrap();
        let rotated = store
            .rotate_token(old.id, &new("worker:mac", "h2"), "worker:mac")
            .unwrap()
            .unwrap();
        let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
        store
            .deploy_step(deploy.id, crate::store::DeployStep::Workers)
            .unwrap();
        let ids = || -> Vec<i64> { store.live_tokens().unwrap().iter().map(|t| t.id).collect() };
        assert!(store.token_used(rotated.id, "socket:1").unwrap());
        assert_eq!(ids(), [old.id, rotated.id]);
        assert!(store.confirm_deploy(deploy.id).unwrap());
        assert_eq!(ids(), [rotated.id]);
        let last = store.audit_rows().unwrap().pop().unwrap();
        assert_eq!(
            (last.0.as_str(), last.1.as_str()),
            ("worker:mac", "token.revoke")
        );
    }

    #[test]
    fn a_rotate_revokes_the_old_token_on_the_new_tokens_first_use() {
        let (store, _) = store();
        let old = store
            .issue_token(&new("worker:mac", "h1"), "admin")
            .unwrap();
        let lost = store
            .rotate_token(old.id, &new("worker:mac", "h2"), "worker:mac")
            .unwrap()
            .unwrap();
        let ids = |store: &Store| -> Vec<i64> {
            store.live_tokens().unwrap().iter().map(|t| t.id).collect()
        };
        assert_eq!(ids(&store), [old.id, lost.id]);
        assert!(store.token_used(old.id, "socket:1").unwrap());
        let rotated = store
            .rotate_token(old.id, &new("worker:mac", "h3"), "worker:mac")
            .unwrap()
            .unwrap();
        assert_eq!(rotated.replaces, Some(old.id));
        assert_eq!(ids(&store), [old.id, rotated.id]);
        assert!(store.token_used(rotated.id, "socket:1").unwrap());
        assert_eq!(ids(&store), [rotated.id]);
        let old = store.token_by_hash("h1").unwrap().unwrap();
        assert_eq!(old.revoked_by.as_deref(), Some("worker:mac"));
        assert!(
            store
                .rotate_token(old.id, &new("worker:mac", "h4"), "worker:mac")
                .unwrap()
                .is_none()
        );
        let actions: Vec<String> = store
            .audit_rows()
            .unwrap()
            .into_iter()
            .map(|(_, action, _)| action)
            .collect();
        assert_eq!(
            actions,
            [
                "token.issue",
                "token.rotate",
                "token.revoke",
                "token.rotate",
                "token.revoke"
            ]
        );
    }

    /// A rotated activation token keeps its activation, so the posts it
    /// writes are stamped and it is revoked when the activation ends.
    #[test]
    fn a_rotated_activation_token_keeps_its_activation() {
        let (store, _) = store();
        let activation =
            crate::store::testing::ended_activation(&store, "surveyor", (0, 1), [None; 5], "h");
        let old = store
            .issue_activation_token(activation, "surveyor", "h1", Timestamp(i64::MAX))
            .unwrap();
        let new = store
            .rotate_token(old.id, &new("role:surveyor", "h2"), "role:surveyor")
            .unwrap()
            .unwrap();
        assert_eq!(new.activation_id, Some(activation));
        assert_eq!(
            store.token_by_hash("h2").unwrap().unwrap().activation_id,
            Some(activation)
        );
    }

    #[test]
    fn a_replacement_revoked_after_its_lookup_is_not_used_and_keeps_the_old_token() {
        let (store, _) = store();
        let old = store
            .issue_token(&new("worker:mac", "h1"), "admin")
            .unwrap();
        let first = store
            .rotate_token(old.id, &new("worker:mac", "h2"), "worker:mac")
            .unwrap()
            .unwrap();
        // A request looked `first` up as live; a rotate with `old` then
        // revokes it before the request records its use.
        store
            .rotate_token(old.id, &new("worker:mac", "h3"), "worker:mac")
            .unwrap()
            .unwrap();
        assert!(!store.token_used(first.id, "socket:1").unwrap());
        let old = store.token_by_hash("h1").unwrap().unwrap();
        assert!(old.live(store.now()));
        assert_eq!(
            store.token_by_hash("h2").unwrap().unwrap().last_used_at,
            None
        );
    }

    const LEASE: std::time::Duration = std::time::Duration::from_secs(60);

    /// A lane token minted under `holder`'s claim on `ticket`, as the
    /// conductor mints one at a job's start; returns its id.
    fn lane(store: &Store, ticket: TicketId, holder: &str, hash: &str) -> i64 {
        store.issue_lane_token(ticket, holder, hash).unwrap().id
    }

    fn works(store: &Store, id: i64) -> bool {
        store.token_used(id, "socket:1").unwrap()
    }

    #[test]
    fn a_job_token_names_its_job_in_its_scope() {
        let (store, _) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        store.claim(t, "run@box", LEASE).unwrap();
        let job = store
            .issue_job_token(t, "run@box", "h1", "t-1-build-1")
            .unwrap();
        let plain = store.issue_lane_token(t, "run@box", "h2").unwrap();
        assert_eq!(job.scope, serde_json::json!({"job": "t-1-build-1"}));
        assert_eq!(plain.scope, serde_json::json!({}));
        assert_eq!(job.ticket, Some(t));
    }

    #[test]
    fn a_lane_token_is_minted_only_under_a_live_claim_and_names_its_ticket_and_gen() {
        let (store, _) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        let error = store.issue_lane_token(t, "run@box", "h1").unwrap_err();
        assert!(matches!(error, StoreError::ClaimLost { .. }), "{error:?}");
        assert!(store.token_by_hash("h1").unwrap().is_none());

        let claim = store.claim(t, "run@box", LEASE).unwrap();
        let token = store.issue_lane_token(t, "run@box", "h1").unwrap();
        assert_eq!(token.identity, format!("lane:{t}"));
        assert_eq!(token.ticket, Some(t));
        assert_eq!(token.claim_gen, Some(claim.generation));
        assert_eq!(token.expires_at, None);
        // Another holder's claim mints nothing.
        assert!(store.issue_lane_token(t, "run@mac", "h2").is_err());
        assert_eq!(store.live_tokens().unwrap(), vec![token]);
        let (actor, action, _) = store.audit_rows().unwrap().pop().unwrap();
        assert_eq!((actor.as_str(), action.as_str()), ("yardd", "token.issue"));
    }

    #[test]
    fn a_lane_token_dies_at_after_merge_done() {
        let (store, _) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        store.claim(t, "run@box", LEASE).unwrap();
        let id = lane(&store, t, "run@box", "h1");
        assert!(works(&store, id));
        let held = crate::store::Held {
            ticket: t,
            holder: "run@box",
            lease: LEASE,
        };
        store
            .finish_ticket(held, None, |_| {
                Ok(("after_merge.done".to_string(), serde_json::json!({})))
            })
            .unwrap();
        assert!(!works(&store, id));
        assert!(store.live_tokens().unwrap().is_empty());
    }

    #[test]
    fn a_lane_token_dies_when_the_ticket_is_asked_to_close() {
        let (store, _) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        store.claim(t, "run@box", LEASE).unwrap();
        let id = lane(&store, t, "run@box", "h1");
        store
            .request_close(t, "close.requested", &json!({"by": "surveyor"}))
            .unwrap();
        assert!(!works(&store, id));
        // The closing pass's claim is a new one: the old token stays dead.
        store.claim_for_close(t, "run@box", LEASE).unwrap();
        assert!(!works(&store, id));
    }

    #[test]
    fn a_lane_token_dies_when_its_lease_runs_out_and_a_new_claim_does_not_revive_it() {
        let (store, clock) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        store.claim(t, "run@box", LEASE).unwrap();
        let id = lane(&store, t, "run@box", "h1");
        clock.advance(LEASE - std::time::Duration::from_millis(1));
        assert!(works(&store, id));
        clock.advance(std::time::Duration::from_millis(1));
        assert!(!works(&store, id));
        assert!(store.live_tokens().unwrap().is_empty());
        // The same holder takes the ticket again: a new claim, a new gen.
        store.claim(t, "run@box", LEASE).unwrap();
        assert!(!works(&store, id));
        let new = lane(&store, t, "run@box", "h2");
        assert!(works(&store, new));
    }

    #[test]
    fn a_claim_retaken_in_the_same_millisecond_as_the_release_kills_the_old_token() {
        let (store, _) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        let first = store.claim(t, "run@box", LEASE).unwrap();
        let id = lane(&store, t, "run@box", "h1");
        store.release_claim(t, "run@box").unwrap();
        let second = store.claim(t, "run@box", LEASE).unwrap();
        assert_eq!(first.claimed_at, second.claimed_at);
        assert_eq!(first.expires_at, second.expires_at);
        assert!(!works(&store, id));
    }

    #[test]
    fn a_park_keeps_the_claim_so_a_token_minted_for_it_works_until_the_lease_ends() {
        let (store, clock) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        store.claim(t, "run@box", LEASE).unwrap();
        let old = lane(&store, t, "run@box", "h1");
        crate::dispatcher::park_here(
            &store,
            t,
            crate::conductor::ParkReason::JobFailed,
            "the build failed".to_string(),
        )
        .unwrap();
        let new = lane(&store, t, "run@box", "h2");
        assert_ne!(old, new);
        assert!(works(&store, new));
        assert!(works(&store, old));
        clock.advance(LEASE);
        assert!(!works(&store, new));
    }

    #[test]
    fn a_stop_revokes_the_lanes_tokens_and_keeps_the_claim() {
        let (store, _) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        let other = crate::store::testing::ticket(&store, "b", &[]).id;
        store.claim(t, "run@box", LEASE).unwrap();
        store.claim(other, "run@box", LEASE).unwrap();
        let id = lane(&store, t, "run@box", "h1");
        let bystander = lane(&store, other, "run@box", "h2");
        crate::dispatcher::park_stopped(&store, t, "flywheel", "stuck".to_string()).unwrap();
        assert!(store.is_claimed(t).unwrap());
        assert!(!works(&store, id));
        assert!(works(&store, bystander));
        let row = store.token_by_hash("h1").unwrap().unwrap();
        assert_eq!(row.revoked_by.as_deref(), Some("flywheel"));
        let events = store.events(t).unwrap();
        assert_eq!(events.last().unwrap().payload["reason"], "stopped");
        // The lane started after the unpark runs with a fresh token.
        let fresh = lane(&store, t, "run@box", "h3");
        assert!(works(&store, fresh));
    }

    #[test]
    fn a_lane_token_is_not_issued_to_a_stopped_lane_or_a_claim_that_moved_on() {
        let (store, _) = store();
        let t = crate::store::testing::ticket(&store, "a", &[]).id;
        store.claim(t, "run@box", LEASE).unwrap();
        let generation = store.live_claim_gen(t).unwrap().unwrap();
        let mut issue = new("lane:t-1", "h1");
        issue.ticket = Some(t);
        issue.claim_gen = Some(generation);
        assert!(
            store
                .issue_lane_token_unless_stopped(&issue, "yardd")
                .unwrap()
                .is_some()
        );
        crate::dispatcher::park_stopped(&store, t, "flywheel", "stuck".to_string()).unwrap();
        assert!(!works(&store, 1));
        // A git call that read the claim before the stop and issues after it:
        // the claim is kept, the stop is not.
        issue.hash = "h2".to_string();
        assert!(
            store
                .issue_lane_token_unless_stopped(&issue, "yardd")
                .unwrap()
                .is_none()
        );
        assert!(store.token_by_hash("h2").unwrap().is_none());
        assert!(store.live_tokens().unwrap().is_empty());
        // Another generation of the claim is not the one the token is for.
        let other = crate::store::testing::ticket(&store, "b", &[]).id;
        store.claim(other, "run@box", LEASE).unwrap();
        let mut stale = new("lane:t-2", "h3");
        stale.ticket = Some(other);
        stale.claim_gen = Some(generation);
        assert!(
            store
                .issue_lane_token_unless_stopped(&stale, "yardd")
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn an_expired_token_is_not_live() {
        let (store, clock) = store();
        let mut short = new("worker:mac", "h1");
        short.expires_at = Some(store.now().plus(std::time::Duration::from_secs(1)));
        let token = store.issue_token(&short, "admin").unwrap();
        assert!(token.live(store.now()));
        clock.advance(std::time::Duration::from_secs(1));
        assert!(!token.live(store.now()));
        assert!(store.live_tokens().unwrap().is_empty());
    }
}
