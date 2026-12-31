//! `POST /api/roles/{id}/host` and `/move`: the owner's choice of the machine
//! a role runs on. Both are signed; what they do is `service/role_hosts.rs`,
//! shared with the commands.

use serde::Deserialize;
use serde_json::{Value, json};

use super::writes::{Refusal, parse};
use crate::service::role_hosts::{self, Ask, Unplaced};
use crate::store::{Store, StoreError};
use crate::values::authority::Actor;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Host {
    host: String,
    #[serde(default)]
    subject: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    subject: String,
    host: String,
    #[serde(default)]
    abandon_lost: bool,
    #[serde(default)]
    confirm: bool,
}

/// A placement rule that refused is a conflict with what is saved, not a
/// failure of the service.
fn refusal(error: StoreError) -> Refusal {
    match error {
        StoreError::Activation(why) => Refusal::coded(409, "placement", &why),
        other => other.into(),
    }
}

pub(super) fn choose(
    store: &Store,
    role: &str,
    body: &[u8],
) -> Result<(Value, Option<i64>), Refusal> {
    let asked: Host = parse(body)?;
    let (placed, text) = role_hosts::choose(
        store,
        &Actor::Owner,
        role,
        asked.subject.as_deref(),
        &asked.host,
    )
    .map_err(refusal)?;
    Ok((json!({ "ok": true, "text": text, "placed": placed }), None))
}

pub(super) fn move_thread(
    store: &Store,
    role: &str,
    body: &[u8],
) -> Result<(Value, Option<i64>), Refusal> {
    let asked: Move = parse(body)?;
    let ask = Ask {
        subject: &asked.subject,
        host: &asked.host,
        abandon_lost: asked.abandon_lost,
        confirm: asked.confirm,
    };
    let (moved, text) =
        role_hosts::move_thread(store, &Actor::Owner, role, &ask).map_err(|error| match error {
            Unplaced::Confirm(reasons) => Refusal::confirm(reasons),
            Unplaced::Store(error) => refusal(error),
        })?;
    Ok((json!({ "ok": true, "text": text, "move": moved }), None))
}
