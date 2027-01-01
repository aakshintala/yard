//! Route-bound lifecycle calls, separate from the lane worker namespace.

use super::{CacheCall, Message, RelayRoute};

/// Refuse calls outside one saved role job. Recovery inventories each saved
/// route separately; the lane inventory never includes these remote jobs.
pub(crate) fn key(call: &Message) -> Option<&str> {
    match call {
        Message::ScrubHandoff { key, .. }
        | Message::RoleInventory { key, .. }
        | Message::RoleLaunch { key, .. }
        | Message::Launch { key, .. }
        | Message::Find { key, .. }
        | Message::Result { key, .. }
        | Message::Tokens { key, .. }
        | Message::Session { key, .. }
        | Message::HubAnswers { key, .. }
        | Message::StopSession { key, .. }
        | Message::Send { key, .. }
        | Message::Fetch { key, .. }
        | Message::Events { key, .. }
        | Message::Cancel { key, .. } => Some(key),
        _ => None,
    }
}

pub(crate) fn role_call(route: &RelayRoute, call: &Message) -> Result<(), String> {
    crate::ports::job_runner::live::check_key(&route.key).map_err(|e| e.to_string())?;
    if route.generation <= 0
        || route.mapping_revision.is_empty()
        || crate::values::job_key::key_ticket(&route.key) != Some("t-0")
        || !matches!(
            crate::values::job_key::key_kind(&route.key),
            Some(
                crate::ports::job_runner::JobKind::Activation
                    | crate::ports::job_runner::JobKind::Helper
            )
        )
    {
        return Err("invalid saved role route".into());
    }
    let key = match call {
        Message::RoleLaunch { key, role, .. } if role == &route.role => key,
        Message::ScrubHandoff { key, .. }
        | Message::RoleInventory { key, .. }
        | Message::Find { key, .. }
        | Message::Result { key, .. }
        | Message::Tokens { key, .. }
        | Message::Session { key, .. }
        | Message::HubAnswers { key, .. }
        | Message::StopSession { key, .. }
        | Message::Send { key, .. }
        | Message::Fetch { key, .. }
        | Message::Events { key, .. } => key,
        Message::Cancel { key, kind, .. }
            if Some(*kind) == crate::values::job_key::key_kind(key) =>
        {
            key
        }
        // The preflight and check of a role's tool and the listing of its own slot
        // guards name no job: the route says whose.
        Message::Tool { .. }
        | Message::ToolCheck { .. }
        | Message::Cache {
            call: CacheCall::Guards,
            ..
        } => &route.key,
        _ => return Err("role lifecycle refuses lane, git and unscoped calls".into()),
    };
    if key != &route.key {
        return Err("role lifecycle key differs from saved route".into());
    }
    Ok(())
}
