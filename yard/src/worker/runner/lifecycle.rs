//! Durable lifecycle route fences. A disconnected retry may find the same
//! job, but cannot claim its key with another account, host or generation.

use super::*;
use crate::worker::protocol::RelayRoute;

impl Runner {
    /// A reconnect inventories only the immutable route it was given. A
    /// missing runner is an RPC error, never an empty inventory. Results,
    /// usage and bounded logs are then read through that same route.
    pub(super) fn role_inventory(&self, key: &str) -> Result<Answer, PortError> {
        check_key(key)?;
        // Only a routed call may use this namespace, even on a legacy runner.
        if !self.config.state.join("role-routes").join(key).exists() {
            return Err(failed("role inventory requires its saved route".into()));
        }
        let found = self.live(key).find(key)?;
        let entry = found.map(|_| JobEntry {
            key: key.to_string(),
            state: dir_state(&self.config.state.join(key)),
            tools: None,
        });
        serde_json::to_value(entry)
            .map(Answer::Value)
            .map_err(|e| failed(e.to_string()))
    }

    pub(super) fn bind_role_call(
        &self,
        route: &RelayRoute,
        call: &Message,
    ) -> Result<(), PortError> {
        crate::worker::protocol::lifecycle::role_call(route, call).map_err(failed)?;
        let target = self
            .config
            .role
            .as_ref()
            .and_then(|r| r.target.as_ref())
            .ok_or_else(|| failed("lifecycle relay requires a provisioned role runner".into()))?;
        // SAFETY: geteuid cannot fail.
        let own = unsafe { libc::geteuid() };
        if route.role != target.name
            || route.account != target.account
            || route.uid != own
            || route.runner != self.config.runner.to_string_lossy()
        {
            return Err(failed(
                "lifecycle route does not match this account runner".into(),
            ));
        }
        self.locked("role-routes", || bind(&self.config.state, route))?
    }
}

fn bind(state: &Path, route: &RelayRoute) -> Result<(), PortError> {
    let dir = state.join("role-routes");
    let path = dir.join(&route.key);
    match fs::read(&path) {
        Ok(bytes) => {
            let saved: RelayRoute =
                serde_json::from_slice(&bytes).map_err(|e| failed(e.to_string()))?;
            if saved != *route {
                return Err(failed("job key belongs to another saved role route".into()));
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fs::create_dir_all(&dir).map_err(|e| failed(e.to_string()))?;
            let text = serde_json::to_string(route).map_err(|e| failed(e.to_string()))?;
            supervise::write_atomic(&path, &text).map_err(|e| failed(e.to_string()))?;
        }
        Err(e) => return Err(failed(e.to_string())),
    }
    Ok(())
}
