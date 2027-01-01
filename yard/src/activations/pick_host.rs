//! The machine new work of a role with a `hosts` list runs on (`docs/design/
//! role-machines.md`, section 1): the first of the list that can take it
//! now, or why none can.
//!
//! Edit for: how the engine goes through a role's list, and what a wait for
//! a machine says. What makes one machine unfit is `host_fit`'s.

use std::collections::HashMap;

use super::host_fit::{self, HostNow};
use super::{remote, tool_check};
use crate::config::{Config, HostKind};
use crate::ports::job_runner::JobRunner;
use crate::store::{Activation, Store, StoreError};

/// What `yardd` knows of a machine now, with its system when that is known.
pub(crate) type Facts<'a> = dyn Fn(&str) -> (HostNow, Option<HostKind>) + 'a;

/// One tick's choices of machines.
pub(super) struct Picker<'a> {
    facts: &'a Facts<'a>,
    /// What holds a role's tool on a machine, by host, role and model: each
    /// is asked once a tick, however much work waits.
    tools: HashMap<(String, String, String), Option<String>>,
}

impl<'a> Picker<'a> {
    pub(super) fn new(facts: &'a Facts<'a>) -> Self {
        Picker {
            facts,
            tools: HashMap::new(),
        }
    }

    /// Place `row`, which has no machine yet, on the first of its role's
    /// list that can start it as `model` now. Otherwise why each cannot.
    pub(super) fn place(
        &mut self,
        store: &Store,
        config: &Config,
        jobs: &dyn JobRunner,
        row: &Activation,
        model: &str,
        versions: &mut tool_check::Versions,
    ) -> Result<Option<String>, StoreError> {
        match self.choose(store, config, jobs, row, model, versions, None)? {
            Ok(host) => {
                store.place_waiting(row, &host)?;
                Ok(None)
            }
            Err(why) => Ok(Some(format!("waits for a machine: {why}"))),
        }
    }

    /// The first machine of the list of `row`'s role that can start it as
    /// `model` now. Otherwise why each cannot. `skip` is the machine a thread
    /// would leave: it is left out, and a machine whose last free session
    /// other placed work waits for is refused, as the move would lose the
    /// conversation for a wait.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn choose(
        &mut self,
        store: &Store,
        config: &Config,
        jobs: &dyn JobRunner,
        row: &Activation,
        model: &str,
        versions: &mut tool_check::Versions,
        skip: Option<&str>,
    ) -> Result<Result<String, String>, StoreError> {
        let role = config.role(&row.role);
        let mut waits = Vec::new();
        for host in role.hosts.iter().flatten() {
            if skip == Some(host) {
                continue;
            }
            let (now, kind) = (self.facts)(host);
            let due = match skip {
                Some(_) => store.role_sessions_due_on(host)?,
                None => 0,
            };
            let why = match role.unmet_need(kind) {
                Some(unmet) => vec![unmet],
                None => host_fit::refusals(store, config, host, &now, due, || {
                    let asked = (host.clone(), row.role.clone(), model.to_string());
                    if let Some(known) = self.tools.get(&asked) {
                        return Ok(known.clone());
                    }
                    let key = remote::candidate_key(&row.job_key(), host);
                    let of = (row.role.as_str(), key.as_str());
                    let holds = tool_check::holds(store, config, jobs, of, model, versions)?
                        .map(|hold| hold.detail);
                    self.tools.insert(asked, holds.clone());
                    Ok(holds)
                })?,
            };
            if why.is_empty() {
                return Ok(Ok(host.clone()));
            }
            let host = crate::config::shown_host(host);
            waits.push(format!("{host}: {}", why.join(", ")));
        }
        Ok(Err(waits.join("; ")))
    }
}
