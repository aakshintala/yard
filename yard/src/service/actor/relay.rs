//! Relay authentication is a distinct transport, never a remote uid passed
//! to local-socket resolution. Only the live worker link calls this entry.

use super::*;
use crate::config::Enforce;
use crate::worker::protocol::RelayRoute;

#[cfg(test)]
mod tests;

pub(crate) fn resolve_relay(
    store: &Store,
    config: &Config,
    token: &str,
    host: &str,
    route: &RelayRoute,
    peer_uid: u32,
) -> Result<Option<Caller>, StoreError> {
    if config.identity.enforce != Enforce::On || route.host != host || route.uid != peer_uid {
        return Ok(None);
    }
    let Some(row) = store.token_by_hash(&hash(token))? else {
        return Ok(None);
    };
    let bound: Option<RelayRoute> = row
        .scope
        .get("relay")
        .and_then(|r| serde_json::from_value(r.clone()).ok());
    if bound.as_ref() != Some(route)
        || row.bind_uid != Some(peer_uid)
        || !row.live(store.now())
        || !store.relay_route_lives(config, route)?
        || !claim_holds(store, &row)?
        || !store.token_used(
            row.id,
            &format!("relay:{host}:{}:{}", route.activation, route.key),
        )?
    {
        return Ok(None);
    }
    Ok(Some(Caller {
        actor: Actor::Identity(row.identity.clone()),
        token: Presented::Valid(Box::new(row)),
    }))
}
