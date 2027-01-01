//! Whether a machine can take a new role session (`docs/design/
//! role-machines.md`, section 8): its cap and the signals yard already keeps,
//! read together. `pick_host` asks it of each machine a role lists.
//!
//! Edit for: what makes a machine unfit for a new role session, and the
//! words that say so.

use crate::config::Config;
use crate::store::{Store, StoreError};

/// What `yardd` knows of a machine now, outside the store.
/// `dispatcher::role_host_now` reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HostNow {
    /// Whether a role's session there can be reached.
    pub(crate) connected: bool,
    /// Its worker registered and has sent no reading since.
    pub(crate) unread: bool,
    /// Why it is past its memory limit, if it is.
    pub(crate) memory: Option<String>,
    /// From when it counts as down for moving threads off it, in ms since
    /// the epoch; `None` while it is not down. Time yardd did not run, a
    /// deploy and a planned worker restart are left out (role-machines.md
    /// section 5).
    pub(crate) down_since: Option<i64>,
}

/// Every reason `host` cannot take a new role session now; empty when it can.
/// `due` is how many sessions wait to start there and count against its cap.
/// `tool` says what holds the role's tool on `host`, as `tool_check::holds`
/// does. That asks the machine and may start a check there, so it is called
/// only when nothing else refuses the host.
pub(crate) fn refusals(
    store: &Store,
    config: &Config,
    host: &str,
    now: &HostNow,
    due: u32,
    tool: impl FnOnce() -> Result<Option<String>, StoreError>,
) -> Result<Vec<String>, StoreError> {
    let mut why = Vec::new();
    if !now.connected {
        why.push("it is not connected".to_string());
    } else if now.unread {
        why.push("it has sent no memory reading since it connected".to_string());
    } else if let Some(memory) = &now.memory {
        why.push(memory.clone());
    }
    if store.activations_held_on(host)? {
        why.push(format!(
            "it is held after startup failures; yard activation resume --host {host} clears that"
        ));
    }
    if let Some(cap) = config.hosts.get(host).and_then(|host| host.role_sessions) {
        let running = store.role_sessions_on(host)?;
        if running.saturating_add(due) >= cap {
            let due = match due {
                0 => String::new(),
                due => format!(", {due} more wait to start there"),
            };
            why.push(format!(
                "it runs {running} role sessions{due} and its role_sessions cap is {cap}"
            ));
        }
    }
    if why.is_empty() {
        why.extend(tool()?);
    }
    Ok(why)
}
