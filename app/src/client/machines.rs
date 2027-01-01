//! Where a role's work is meant to run and where it runs, as the reads give it, and the one set
//! of words every screen draws for it (`yard/docs/design/role-machines.md`, section 9). A null is
//! not known: a selected machine never stands in for an actual one.

use serde::Deserialize;

/// One activation's or run's `machines`. Every field may be null or, with an older server, absent.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Machines {
    pub(crate) selected_host: Option<String>,
    pub(crate) generation: Option<i64>,
    pub(crate) actual_host: Option<String>,
    /// `role account` or `legacy shared account`.
    pub(crate) account_label: Option<String>,
    /// `queued`, `running`, `ended`, `blocked`, `waiting for machine`, `stop pending` or
    /// `unknown`; a helper's may be `starting` or how it ended.
    pub(crate) state: Option<String>,
    pub(crate) blocking_reason: Option<String>,
    /// `pending`, `uncertain` or `waiting for machine`; null when no message waits.
    pub(crate) delivery_state: Option<String>,
}

fn machine(kind: &str, host: Option<&str>) -> String {
    format!("{kind} machine {}", host.unwrap_or("unknown"))
}

impl Machines {
    /// Whether the read says anything of a machine: a job reader's says nothing.
    pub(crate) fn recorded(&self) -> bool {
        self.selected_host.is_some()
            || self.actual_host.is_some()
            || self.blocking_reason.is_some()
            || self.delivery_state.is_some()
    }

    /// The selected and actual machines, apart.
    pub(crate) fn hosts(&self) -> String {
        format!(
            "{} · {}",
            machine("selected", self.selected_host.as_deref()),
            machine("actual", self.actual_host.as_deref())
        )
    }

    /// The state in words; none when the read gives none.
    pub(crate) fn state_word(&self) -> Option<&str> {
        match self.state.as_deref() {
            Some("unknown") => Some("state unknown"),
            state => state,
        }
    }

    /// The state, why it waits, and any message not known to be delivered.
    fn waits(&self) -> Vec<String> {
        let state = match (self.state_word(), &self.blocking_reason) {
            (Some("blocked"), Some(why)) if why.contains(" can't start on ") => Some(why.clone()),
            (Some(state), Some(why)) => Some(format!("{state}: {why}")),
            (None, Some(why)) => Some(why.clone()),
            (state, None) => state.map(str::to_owned),
        };
        let delivery = self
            .delivery_state
            .as_ref()
            .map(|d| format!("delivery {d}"));
        state.into_iter().chain(delivery).collect()
    }

    /// Machines, state, reason and any message not known to be delivered.
    pub(crate) fn status(&self) -> String {
        let mut out = vec![self.hosts()];
        out.extend(self.waits());
        out.join(" · ")
    }

    /// The route a run was given: its generation and the account it used.
    pub(crate) fn route(&self) -> String {
        let generation = self
            .generation
            .map_or("unknown".to_owned(), |g| g.to_string());
        let account = self.account_label.as_deref().unwrap_or("account unknown");
        format!("generation {generation} · {account}")
    }

    /// [`Machines::status`] with the route and, as the CLI says it, that no message waits.
    pub(crate) fn full(&self) -> String {
        let none = match self.delivery_state {
            Some(_) => "",
            None => " · no pending delivery",
        };
        format!("{}{none} · {}", self.status(), self.route())
    }

    /// Whether "is working" or "is waiting to start" alone would mislead: it waits on a machine,
    /// a stop or a hold, its state is not known, it runs elsewhere than selected, or a message to
    /// a session that has started has not arrived.
    pub(crate) fn needs_words(&self) -> bool {
        let state = self.state.as_deref().unwrap_or_default();
        let elsewhere = state != "ended"
            && self.actual_host.is_some()
            && self.selected_host.is_some()
            && self.actual_host != self.selected_host;
        let undelivered = match self.delivery_state.as_deref() {
            Some("pending") => state != "queued",
            Some(_) => true,
            None => false,
        };
        self.blocking_reason.is_some()
            || matches!(
                state,
                "blocked" | "waiting for machine" | "stop pending" | "unknown"
            )
            || elsewhere
            || undelivered
    }
}

/// One entry of a thread's or a list row's `role_machines[]`: the role's machine for this thread.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct InThread {
    pub(crate) role: String,
    /// Null for a role with a list.
    #[serde(default)]
    pub(crate) default_host: Option<String>,
    /// The role's list of machines for new work, first choice first; empty for a role without one.
    #[serde(default)]
    pub(crate) hosts: Vec<String>,
    /// The machine saved for this thread; null while it follows the default.
    #[serde(default)]
    pub(crate) saved_override: Option<String>,
    #[serde(default)]
    pub(crate) selected_host: Option<String>,
    #[serde(default)]
    pub(crate) sessions: Vec<Session>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Session {
    pub(crate) activation: i64,
    #[serde(default)]
    pub(crate) machines: Machines,
}

impl InThread {
    /// What a list row says of the role in place of its plain activity line, state first since a
    /// row is cut; none while the plain line is the whole truth.
    pub(crate) fn wait(&self) -> Option<String> {
        let m = &self
            .sessions
            .iter()
            .find(|s| s.machines.needs_words())?
            .machines;
        let mut out = m.waits();
        out.push(m.hosts());
        Some(out.join(" · "))
    }

    /// The machine now selected for this thread, beside the default when the thread has its own:
    /// one equal to the default too, since it stays when the default changes.
    pub(crate) fn selected(&self) -> String {
        let selected = self.selected_host.as_deref().unwrap_or("unknown");
        match self.saved_override {
            Some(_) if !self.hosts.is_empty() => {
                let list = self.hosts.join(", ");
                format!("{selected}, kept for this thread (new work: first free of {list})")
            }
            Some(_) => {
                let default = self.default_host.as_deref().unwrap_or("unknown");
                format!("{selected}, set for this thread (default {default})")
            }
            None => selected.to_owned(),
        }
    }
}

/// A role's `machines`: its default or list, the threads with their own placement and work now, and its
/// queued and running activations.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct OfRole {
    /// Null for a role with a list.
    #[serde(default)]
    pub(crate) default_host: Option<String>,
    /// The role's list of machines for new work, first choice first; empty for a role without one.
    #[serde(default)]
    pub(crate) hosts: Vec<String>,
    #[serde(default)]
    pub(crate) placements: Vec<Placement>,
    #[serde(default)]
    pub(crate) active: Vec<Active>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Placement {
    pub(crate) subject: String,
    pub(crate) host: String,
    pub(crate) generation: i64,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Active {
    /// The role, on a machine's list of members; a role's own list leaves it out.
    #[serde(default)]
    pub(crate) role: Option<String>,
    pub(crate) activation: i64,
    pub(crate) subject: String,
    #[serde(default)]
    pub(crate) machines: Machines,
}

/// A subject as people see it: a stored `topic:<id>` is a thread.
pub(crate) fn subject(stored: &str) -> String {
    match stored.strip_prefix("topic:") {
        Some(id) => format!("Thread {id}"),
        None => stored.to_owned(),
    }
}

/// A machine's `role_members`: the role activations and helper jobs placed on it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Members {
    pub(crate) roles: Vec<Active>,
    pub(crate) helpers: Vec<Helper>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub(crate) struct Helper {
    pub(crate) job: i64,
    /// `starting`, `running`, `unknown` or how it ended.
    #[serde(default)]
    pub(crate) status: Option<String>,
    #[serde(default)]
    pub(crate) blocking_reason: Option<String>,
    #[serde(default)]
    pub(crate) selected_host: Option<String>,
    #[serde(default)]
    pub(crate) actual_host: Option<String>,
    #[serde(default)]
    pub(crate) role: Option<String>,
}

impl Helper {
    pub(crate) fn machines(&self) -> Machines {
        Machines {
            selected_host: self.selected_host.clone(),
            actual_host: self.actual_host.clone(),
            state: self.status.clone(),
            blocking_reason: self.blocking_reason.clone(),
            ..Machines::default()
        }
    }
}

/// A machine's `role_hold`: role starts that failed there, and the hold they led to.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub(crate) struct Hold {
    pub(crate) failures: u32,
    pub(crate) held: bool,
    /// The command that clears it.
    pub(crate) remedy: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::Machines;

    #[test]
    fn remote_hold_first_line_replaces_bare_blocked_state() {
        let line = "Brok can't start on second: Claude isn't signed in there";
        let machine = Machines {
            state: Some("blocked".into()),
            blocking_reason: Some(line.into()),
            ..Machines::default()
        };
        assert_eq!(machine.waits(), vec![line]);
    }
}
