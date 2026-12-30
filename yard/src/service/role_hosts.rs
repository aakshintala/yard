//! `yard role host` and `yard role move`, and the console's routes for them:
//! which machine a role's sessions run on (docs/design/role-machines.md,
//! sections 1 and 5).
//!
//! Edit for: what a placement request answers. The rules, and who may ask,
//! are the store's, in `store/role_placements.rs` and `store/role_moves.rs`.

use serde_json::{Value, json};

use crate::store::{MoveAnswer, MoveAsk, Store, StoreError, Subject};
use crate::values::authority::Actor;
use crate::values::host_names::shown_host;

/// Why a request changed nothing.
#[derive(Debug, thiserror::Error)]
pub(super) enum Unplaced {
    /// It needs `--confirm`, and this is what it would do.
    #[error("nothing moved; run it again with --confirm to go on:\n  {}", .0.join("\n  "))]
    Confirm(Vec<String>),
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// A move as the caller typed it.
pub(super) struct Ask<'a> {
    pub subject: &'a str,
    pub host: &'a str,
    pub abandon_lost: bool,
    pub confirm: bool,
}

pub(super) fn choose(
    store: &Store,
    actor: &Actor,
    role: &str,
    subject: Option<&str>,
    host: &str,
) -> Result<(Value, String), StoreError> {
    let text = match subject {
        Some(subject) => {
            store.set_role_subject_host(actor, role, Subject::parse(subject)?, host)?;
            format!("{role} on {subject} starts on {}", shown_host(host))
        }
        None => {
            store.set_role_host(actor, role, host)?;
            format!(
                "{role} starts new threads on {}; threads that have a machine stay there",
                shown_host(host)
            )
        }
    };
    Ok((
        json!({ "role": role, "subject": subject, "host": host }),
        text,
    ))
}

pub(super) fn move_thread(
    store: &Store,
    actor: &Actor,
    role: &str,
    ask: &Ask<'_>,
) -> Result<(Value, String), Unplaced> {
    let ask = MoveAsk {
        role,
        subject: Subject::parse(ask.subject)?,
        host: ask.host,
        abandon_lost: ask.abandon_lost,
        confirm: ask.confirm,
    };
    match store.move_role(actor, &ask)? {
        MoveAnswer::Confirm(reasons) => Err(Unplaced::Confirm(reasons)),
        MoveAnswer::Moved(asked) => {
            let text = asked.words();
            let value = serde_json::to_value(asked).map_err(StoreError::Json)?;
            Ok((value, text))
        }
    }
}
