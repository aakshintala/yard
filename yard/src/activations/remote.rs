//! The route of a role's job on another machine (`docs/design/
//! role-machines.md`, sections 2 and 3): one answer for the runner, the
//! relay and the token.
//!
//! Edit for: where a placed role's job is sent, what holds its start before
//! any call to that machine, and when its relay is opened again.

use crate::config::{Config, Enforce};
use crate::ports::PortError;
use crate::ports::job_runner::role::RemoteRole;
use crate::ports::job_runner::{JobRunner, LaneToken};
use crate::store::{Activation, Helper, Placement, RoleMapping, RoleRoute, Store, StoreError};
use crate::types::Timestamp;
use crate::values::relay::RelayRoute;

/// `saved` as the relay of the job `key` carries it; `None` for a route on
/// `yardd`'s own machine.
fn relay_of(row: &Activation, key: &str, saved: RoleRoute) -> Option<RelayRoute> {
    Some(RelayRoute {
        uid: saved.remote_uid()?,
        role: row.role.clone(),
        activation: row.id,
        key: key.to_string(),
        host: saved.placement.host,
        generation: saved.placement.generation,
        account: saved.account?,
        runner: saved.runner?,
        mapping_revision: saved.mapping_revision,
    })
}

/// The relay route of `row`'s own session, from its saved route.
fn saved_relay(store: &Store, row: &Activation) -> Result<Option<RelayRoute>, StoreError> {
    Ok(store
        .role_route(row.id)?
        .and_then(|saved| relay_of(row, &row.job_key(), saved)))
}

/// The relay route of the plain job `helper`, from its activation's saved
/// route; `None` for one that runs on `yardd`'s own machine or a lane host.
fn helper_relay(store: &Store, helper: &Helper) -> Result<Option<RelayRoute>, StoreError> {
    let Some(row) = store.routed_activation(&helper.key)? else {
        return Ok(None);
    };
    Ok(store
        .role_route(row.id)?
        .and_then(|saved| relay_of(&row, &helper.key, saved)))
}

/// The route a start was bound to.
pub(super) struct Bound {
    mapping: RoleMapping,
    /// `None` on `yardd`'s own machine.
    pub(super) relay: Option<RelayRoute>,
}

/// Save the route of `row`, about to start, by its placement and mapping.
pub(super) fn bind(store: &Store, config: &Config, row: &Activation) -> Result<Bound, String> {
    let read = |error: StoreError| error.to_string();
    let placement = store.activation_placement(row.id).map_err(read)?;
    let mapping = config.role_mapping(&row.role, &placement.host)?;
    store
        .bind_role_route(row, &mapping, &config.service.host)
        .map_err(read)?;
    let relay = saved_relay(store, row).map_err(read)?;
    Ok(Bound { mapping, relay })
}

/// Record `token` as the session's: good through its relay alone on another
/// machine, else from the uid of `account`, when the role has one here.
pub(super) fn issue_token(
    store: &Store,
    config: &Config,
    row: &Activation,
    bound: &Bound,
    token: &str,
    expires: Timestamp,
    account: Option<u32>,
) -> Result<(), String> {
    let hash = crate::service::actor::hash(token);
    match &bound.relay {
        Some(route) => store.issue_relay_token(
            config.identity.enforce == Enforce::On,
            &bound.mapping,
            route,
            &hash,
            expires,
        ),
        None => store.issue_activation_token_for(row.id, &row.role, &hash, expires, account),
    }
    .map(drop)
    .map_err(|error| error.to_string())
}

/// Open the relay of the plain job `helper`, about to start, and issue the
/// token its `yard` commands present there; `None` for one that does not run
/// on another machine, which holds no token.
pub(super) fn helper_token(
    store: &Store,
    config: &Config,
    jobs: &dyn JobRunner,
    helper: &Helper,
    expires: Timestamp,
) -> Result<Option<LaneToken>, String> {
    let read = |error: StoreError| error.to_string();
    let Some(route) = helper_relay(store, helper).map_err(read)? else {
        return Ok(None);
    };
    let mapping = config.role_mapping(&route.role, &route.host)?;
    jobs.open_relay(&route.key)
        .map_err(|error| format!("its relay cannot be opened: {error}"))?;
    let token = crate::service::actor::generate(crate::service::actor::Kind::Helper)
        .map_err(|_| "no random bytes for its token".to_string())?;
    store
        .issue_relay_token(
            config.identity.enforce == Enforce::On,
            &mapping,
            &route,
            &crate::service::actor::hash(&token),
            expires,
        )
        .map_err(read)?;
    Ok(Some(LaneToken(token)))
}

/// What sets a [`candidate_key`]'s host apart from the job's own key.
const ON: &str = "-on-";

/// The key the runner is asked by whether `host` could take the unplaced job
/// `key`: it names the host, since no placement does yet. The host is in hex,
/// as a key holds only letters, digits, `-` and `_`. No job runs under it.
pub(super) fn candidate_key(key: &str, host: &str) -> String {
    let hex: String = host.bytes().map(|byte| format!("{byte:02x}")).collect();
    format!("{key}{ON}{hex}")
}

/// The key a [`candidate_key`]'s question carries to the other machine, which
/// binds the first route it sees under a key and takes only an activation's
/// or a helper's. The job's own may yet be bound by a launch of another
/// generation, so this one has the mapping's digest for a time: no job's
/// key, and a new one when the mapping changes.
fn asking_key(row: &Activation, mapping_revision: &str) -> String {
    let digest = crate::service::owner::sha256_hex(mapping_revision.as_bytes());
    let digits = digest
        .chars()
        .take(15)
        .filter_map(|digit| digit.to_digit(16));
    let at = digits.fold(0u64, |at, digit| at * 16 + u64::from(digit));
    format!("t-0-activation-{at}-{}", row.id)
}

/// The job's key and the host a [`candidate_key`] names.
fn candidate(key: &str) -> Option<(&str, String)> {
    let (job, hex) = key.rsplit_once(ON)?;
    let bytes: Option<Vec<u8>> = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect();
    Some((job, String::from_utf8(bytes?).ok()?))
}

/// Where the job keyed `key` runs when that is another machine: by its
/// activation's saved route, whatever the config says since, or before one
/// is saved by the mapping for the placement's host. A job placed elsewhere
/// with no mapping is an error, so it never runs here instead. A
/// [`candidate_key`] is answered as if its job were placed on its host.
pub(crate) fn remote_role(
    store: &Store,
    config: &Config,
    key: &str,
) -> Result<Option<RemoteRole>, PortError> {
    let failed = |message: String| PortError::Failed {
        port: "job_runner",
        message,
    };
    let read = |error: StoreError| failed(error.to_string());
    let asked = candidate(key);
    let job = asked.as_ref().map_or(key, |(job, _)| *job);
    let Some(row) = store.routed_activation(job).map_err(read)? else {
        return Ok(None);
    };
    let candidate = asked.is_some();
    let saved = match &asked {
        Some(_) => None,
        None => store.role_route(row.id).map_err(read)?,
    };
    let route = match saved {
        Some(saved) => saved,
        None => {
            let placement = match asked {
                Some((_, host)) => Placement {
                    host,
                    generation: 1,
                },
                None => store.activation_placement(row.id).map_err(read)?,
            };
            if placement.host == config.service.host {
                return Ok(None);
            }
            let mapping = config
                .role_mapping(&row.role, &placement.host)
                .map_err(failed)?;
            RoleRoute {
                key: row.job_key(),
                placement,
                mapping_revision: mapping.revision().map_err(read)?,
                account: mapping.account,
                runner: mapping.runner,
            }
        }
    };
    // The target refuses a launch under any digest but its own, so a mapping
    // that is gone launches nothing; a job already there needs none.
    let policy_digest = config
        .role_mapping(&row.role, &route.placement.host)
        .ok()
        .and_then(|mapping| mapping.remote)
        .map(|remote| remote.policy_digest)
        .unwrap_or_default();
    let key = match candidate {
        true => asking_key(&row, &route.mapping_revision),
        false => key.to_string(),
    };
    Ok(relay_of(&row, &key, route).map(|route| RemoteRole {
        route,
        policy_digest,
    }))
}

/// Why the start of `row` on another machine is held, by what `yardd` itself
/// knows; `None` for one it may ask that machine about, or on this one.
pub(super) fn refused(
    store: &Store,
    config: &Config,
    row: &Activation,
) -> Result<Option<super::hold_alert::Hold>, StoreError> {
    use super::hold_alert::Hold;
    let host = store.activation_placement(row.id)?.host;
    if host == config.service.host {
        return Ok(None);
    }
    let mapping = match config.role_mapping(&row.role, &host) {
        Ok(mapping) => mapping,
        Err(reason) => return Ok(Some(Hold::new("mapping", reason))),
    };
    if let Some(why) = config.remote_role_refusal(&row.role, &host) {
        let cause = if config.identity.enforce != Enforce::On {
            "enforcement"
        } else {
            "route"
        };
        return Ok(Some(Hold::new(cause, why)));
    }
    let changed = match store.role_route(row.id)? {
        Some(saved) => saved.mapping_revision != mapping.revision()?,
        None => false,
    };
    Ok(changed.then(|| {
        Hold::new("mapping-changed", format!(
            "the account mapping of role {} for host {host} changed after this run's route was saved",
            row.role
        ))
    }))
}

/// Make sure the relay of `row`, a running session on another machine, is
/// open: a lost link, and a restart of `yardd`, its worker or the account's
/// runner, each closed it. One that cannot be opened is tried again at the
/// next tick; the session runs on.
pub(super) fn reopen(store: &Store, jobs: &dyn JobRunner, row: &Activation) {
    if row.stop_requested_at.is_some() {
        return;
    }
    if let Err(error) = open_again(jobs, saved_relay(store, row)) {
        eprintln!("yardd: relay of activation A-{}: {error}", row.id);
    }
}

/// [`reopen`] for the running plain job `helper`, whose relay is its own. A
/// kept one outlives its activation, and its relay with it.
pub(super) fn reopen_helper(store: &Store, jobs: &dyn JobRunner, helper: &Helper) {
    if helper.handle.is_none() {
        return;
    }
    if let Err(error) = open_again(jobs, helper_relay(store, helper)) {
        eprintln!("yardd: relay of helper job {}: {error}", helper.id.0);
    }
}

fn open_again(
    jobs: &dyn JobRunner,
    relay: Result<Option<RelayRoute>, StoreError>,
) -> Result<(), String> {
    match relay.map_err(|error| error.to_string())? {
        Some(route) => jobs
            .open_relay(&route.key)
            .map_err(|error| error.to_string()),
        None => Ok(()),
    }
}
