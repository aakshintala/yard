//! `yard token`: issue, list, revoke and rotate. These rules hold under every
//! `enforce` value: issue, list and revoke are admin only, rotate acts on the
//! caller's own token, and a bad token is refused.
//!
//! Holds: Token format and hash; `yard token`.
//!
//! Edit it for: How a token is made and checked (design:
//! `docs/design/identities.md`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::json;

use super::actor::{self, Actor, Caller, Kind, Presented};
use crate::cli::{CliError, Output, TokenCommand};
use crate::config::{Config, Identity};
use crate::ports::PortError;
use crate::store::machine_asks::DELETED;
use crate::store::{NewToken, Revoke, Store, StoreError, Token};
use crate::types::{TicketId, Timestamp};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn unauthorized() -> CliError {
    CliError::Service("unauthorized".to_string())
}

fn refused(reason: &str) -> CliError {
    CliError::Service(reason.to_string())
}

/// Run a `yard token` command as `caller`.
pub(crate) fn token_command(
    command: &TokenCommand,
    caller: &Caller,
    store: &Store,
    config: &Config,
) -> Result<Output, CliError> {
    let identity = &config.identity;
    if caller.token.is_rejected() {
        return Err(unauthorized());
    }
    let actor = caller.actor.name();
    if !matches!(command, TokenCommand::Rotate) && caller.actor != Actor::Admin {
        return Err(refused("only admin manages tokens"));
    }
    match command {
        TokenCommand::Issue {
            identity: name,
            bind_uid,
            expires_days,
        } => {
            let kind = match Kind::of(name) {
                Some(kind @ (Kind::Role | Kind::Worker | Kind::Owner)) => kind,
                _ => {
                    return Err(refused(&format!(
                        "{name} cannot hold a token: use role:<name>, worker:<host>, \
                         worker:review or owner"
                    )));
                }
            };
            if let Some(role) = actor::role_of(name)
                && config.grants(role).is_none()
            {
                return Err(refused(&format!(
                    "{name} cannot hold a token: {role} is not a role: the \
                     config has no [roles.{role}]"
                )));
            }
            if kind == Kind::Role && bind_uid.is_none() {
                return Err(CliError::Usage(format!(
                    "{name} is a role token: give --bind-uid <uid>"
                )));
            }
            // The owner's sessions reach yardd over the network, where a
            // bound token is refused (identities.md, section 1).
            if kind == Kind::Owner && bind_uid.is_some() {
                return Err(CliError::Usage(
                    "owner is not bound to a uid: leave out --bind-uid".to_string(),
                ));
            }
            let days = expires_days.unwrap_or(default_days(kind, identity));
            let scope = match name.as_str() {
                "worker:review" => json!({"review": true}),
                _ => json!({}),
            };
            let (token, row) = mint(store, kind, name, scope, *bind_uid, days, &actor, None)?;
            let value = json!({"token": token, "issued": row});
            Ok(Output {
                value,
                text: token,
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
        TokenCommand::List => {
            let tokens = store.list_tokens(&actor)?;
            let text = tokens.iter().map(line).collect::<Vec<_>>().join("\n");
            Ok(Output {
                value: serde_json::to_value(tokens)?,
                text,
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
        TokenCommand::Revoke { id, identity, all } => {
            let which = match (id, identity, all) {
                (Some(id), None, false) => Revoke::Id(*id),
                (None, Some(identity), false) => Revoke::Identity(identity),
                (None, None, true) => Revoke::All,
                _ => {
                    return Err(CliError::Usage(
                        "give one of <id>, --identity, --all".into(),
                    ));
                }
            };
            let revoked = store.revoke_tokens(&which, &actor)?;
            if let Revoke::Id(id) = which
                && revoked.is_empty()
            {
                return Err(refused(&format!("token {id} is not live")));
            }
            let text = format!("revoked {}", revoked.len());
            Ok(Output {
                value: serde_json::to_value(revoked)?,
                text,
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
        TokenCommand::Rotate => {
            let Presented::Valid(old) = &caller.token else {
                return Err(refused("rotate needs the token it replaces: none was sent"));
            };
            let kind = match Kind::of(&old.identity) {
                Some(kind @ (Kind::Role | Kind::Worker | Kind::Owner)) => kind,
                _ => return Err(refused("a lane token is not rotated")),
            };
            let days = default_days(kind, identity);
            let scope = old.scope.clone();
            let (token, row) = mint(
                store,
                kind,
                &old.identity,
                scope,
                old.bind_uid,
                days,
                &actor,
                Some(old.id),
            )?;
            Ok(Output {
                value: json!({"token": token, "issued": row, "replaces": old.id}),
                text: token,
                code: 0,
                raw: false,
                notes: Vec::new(),
            })
        }
    }
}

/// The identity a rented host's worker holds.
pub(crate) fn rented_identity(host: &str) -> String {
    format!("worker:{host}")
}

/// Issue the token of a rented host's worker, in place of every one it held.
/// `yardd` calls this itself, under the person's yes to rent the machine:
/// `question` is the one they answered, and both the row and its `audit` line
/// name it. No command reaches it, so no role may issue by it
/// (machines.md, "The worker token"). Refused for a machine that is leaving or
/// gone, whose access was cut.
pub(crate) fn issue_rented(
    store: &Store,
    host: &str,
    days: u32,
    question: &str,
) -> Result<String, CliError> {
    let name = rented_identity(host);
    if question.is_empty() || host.is_empty() || name == "worker:review" {
        return Err(refused("no yes allows a worker token for this host"));
    }
    let actor = format!("yardd (yes {question})");
    // One transaction: a yes to delete the machine comes before it or after.
    store.joined(|| {
        let stays = store
            .live_rented_machine(host)?
            .is_some_and(|machine| machine.wanted != DELETED && machine.leaving_step.is_none());
        if !stays {
            return Err(refused("this host's machine is leaving or gone"));
        }
        store.revoke_tokens(&Revoke::Identity(&name), &actor)?;
        let scope = json!({"yes": question});
        let (token, _) = mint(store, Kind::Worker, &name, scope, None, days, &actor, None)?;
        Ok(token)
    })
}

/// The hashes of the tokens a rented host's worker may still use `secs` from
/// now.
pub(crate) fn rented_hashes(
    store: &Store,
    host: &str,
    secs: u32,
) -> Result<Vec<String>, StoreError> {
    let at = store.now().0.saturating_add(i64::from(secs) * 1000);
    store.token_hashes(&rented_identity(host), Timestamp(at))
}

fn default_days(kind: Kind, identity: &Identity) -> u32 {
    match kind {
        Kind::Role => identity.role_token_days,
        _ => identity.worker_token_days,
    }
}

/// Make a token and store its hash: a fresh issue, or with `replaces` a
/// rotate, which is refused when `replaces` was already revoked. A rotate
/// leaves `replaces` live until the new token is first used.
#[allow(clippy::too_many_arguments)]
fn mint(
    store: &Store,
    kind: Kind,
    name: &str,
    scope: serde_json::Value,
    bind_uid: Option<u32>,
    days: u32,
    actor: &str,
    replaces: Option<i64>,
) -> Result<(String, Token), CliError> {
    let token = actor::generate(kind).map_err(|_| refused("no random bytes for a token"))?;
    let expires_at = store.now().0.saturating_add(
        i64::try_from(DAY.as_millis())
            .unwrap_or(i64::MAX)
            .saturating_mul(i64::from(days)),
    );
    let new = NewToken {
        identity: name.to_string(),
        hash: actor::hash(&token),
        scope,
        bind_uid,
        ticket: None,
        claim_gen: None,
        expires_at: Some(Timestamp(expires_at)),
    };
    let row = match replaces {
        None => store.issue_token(&new, actor)?,
        Some(old) => store
            .rotate_token(old, &new, actor)?
            .ok_or_else(|| refused("the token was already rotated or revoked"))?,
    };
    Ok((token, row))
}

/// One token as `yard token list` prints it: id, identity, the ticket a
/// lane token was issued for or `-`, bound uid or `-`, expiry or `-`, last
/// use or `-`, where from or `-`.
fn line(token: &Token) -> String {
    let or_dash = |value: Option<String>| value.unwrap_or_else(|| "-".to_string());
    format!(
        "{}\t{}\t{}\t{}\t{}\t{}\t{}",
        token.id,
        token.identity,
        or_dash(token.ticket.map(|ticket| ticket.to_string())),
        or_dash(token.bind_uid.map(|uid| uid.to_string())),
        or_dash(token.expires_at.map(|at| at.0.to_string())),
        or_dash(token.last_used_at.map(|at| at.0.to_string())),
        or_dash(token.last_used_from.clone()),
    )
}

/// The lane tokens `yardd` has issued, by ticket, so a lane's many launches
/// and git calls share one token while its claim lasts. The token itself is
/// kept in memory only: the store has its hash.
#[derive(Clone, Default)]
pub(crate) struct LaneTokens(Arc<Mutex<HashMap<TicketId, (i64, String)>>>);

impl LaneTokens {
    /// `ticket`'s lane token: the one already issued under its live claim, or
    /// a new one. `None` when the ticket has no live claim or its lane is
    /// stopped, whose tokens a stop revoked; an error when the
    /// store cannot be read or a token cannot be made.
    pub(crate) fn for_ticket(
        &self,
        store: &Store,
        ticket: TicketId,
    ) -> Result<Option<String>, PortError> {
        let failed = |error: &dyn std::fmt::Display| PortError::Failed {
            port: "lane token",
            message: format!("no token for {ticket}: {error}"),
        };
        let Some(generation) = store
            .live_claim_gen(ticket)
            .map_err(|error| failed(&error))?
        else {
            return Ok(None);
        };
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((held_gen, token)) = held.get(&ticket)
            && *held_gen == generation
            && store
                .token_by_hash(&actor::hash(token))
                .map_err(|error| failed(&error))?
                .is_some_and(|row| row.live(store.now()))
        {
            return Ok(Some(token.clone()));
        }
        let token = actor::generate(Kind::Lane).map_err(|_| failed(&"no random bytes"))?;
        let new = NewToken {
            identity: format!("lane:{ticket}"),
            hash: actor::hash(&token),
            scope: json!({}),
            bind_uid: None,
            ticket: Some(ticket),
            claim_gen: Some(generation),
            expires_at: None,
        };
        // Refused, with nothing kept, for a claim that lapsed or a lane
        // stopped since the read above: a stop keeps the claim.
        let issued = store
            .issue_lane_token_unless_stopped(&new, "yardd")
            .map_err(|error| failed(&error))?;
        if issued.is_none() {
            held.remove(&ticket);
            return Ok(None);
        }
        held.insert(ticket, (generation, token.clone()));
        Ok(Some(token))
    }
}
