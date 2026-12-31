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
    resolve_attested(store, config, token, host, route, peer_uid, false)
}

/// Retired helpers retain only their own slot-free cleanup on the same
/// attested route. The caller must dispatch no other command with this result.
pub(crate) fn resolve_relay_cleanup(
    store: &Store,
    config: &Config,
    token: &str,
    host: &str,
    route: &RelayRoute,
    peer_uid: u32,
) -> Result<Option<Caller>, StoreError> {
    resolve_attested(store, config, token, host, route, peer_uid, true)
}

fn resolve_attested(
    store: &Store,
    config: &Config,
    token: &str,
    host: &str,
    route: &RelayRoute,
    peer_uid: u32,
    cleanup: bool,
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
    // A mapping that is gone answers for no route.
    let Ok(mapping) = config.role_mapping(&route.role, &route.host) else {
        return Ok(None);
    };
    if bound.as_ref() != Some(route)
        || row.bind_uid != Some(peer_uid)
        || if cleanup {
            row.identity != format!("helper:{}", route.key)
                || row.scope.get("job").and_then(|key| key.as_str()) != Some(&route.key)
                || row.claim_gen.is_some()
                || !store.relay_route_matches(&mapping, route)?
        } else {
            !row.live(store.now())
                || !store.relay_route_lives(&mapping, route)?
                || !claim_holds(store, &row)?
                || !store.token_used(
                    row.id,
                    &format!("relay:{host}:{}:{}", route.activation, route.key),
                )?
        }
    {
        return Ok(None);
    }
    Ok(Some(Caller {
        actor: Actor::Identity(row.identity.clone()),
        token: Presented::Valid(Box::new(row)),
    }))
}
