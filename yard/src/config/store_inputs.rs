//! Yard-side conversion of configuration into passive storage inputs.
//! Compatibility Store builders and the role mapping stay here; opening a
//! configured store is in `settings/opening.rs`; SQL checks and backfills stay in store.

use std::collections::BTreeMap;

use super::Config;
use super::role::RoleMachine;
use crate::store::{FormInputs, RemoteMapping, RoleMapping, Store};

impl Config {
    /// The account mapping of role `name` on `host`, as a role route is held
    /// to it; an error naming the role and host when another machine has no
    /// `[roles.<name>.machines.<host>]`.
    pub(crate) fn role_mapping(&self, name: &str, host: &str) -> Result<RoleMapping, String> {
        let mut role = self.role(name);
        if host != self.service.host {
            let machine = role
                .machines
                .remove(host)
                .ok_or_else(|| format!("role {name} has no account mapping for host {host}"))?;
            return Ok(RoleMapping {
                runner: Some(machine.runner.to_string_lossy().into_owned()),
                account: Some(machine.account),
                remote: Some(RemoteMapping {
                    uid: machine.uid,
                    policy_digest: machine.policy_digest,
                }),
                granted: self.grants(name).is_some(),
            });
        }
        Ok(RoleMapping {
            runner: role
                .runner_socket()
                .map(|path| path.to_string_lossy().into_owned()),
            account: role.account,
            remote: None,
            granted: self.grants(name).is_some(),
        })
    }

    /// Every role's accounts on other hosts, for a start to see whether a
    /// reload changed them.
    pub(crate) fn role_machines(&self) -> BTreeMap<&str, &BTreeMap<String, RoleMachine>> {
        self.roles
            .iter()
            .flatten()
            .filter(|(_, role)| !role.machines.is_empty())
            .map(|(name, role)| (name.as_str(), &role.machines))
            .collect()
    }
}

pub(crate) trait StoreHints {
    fn with_environment_hints(self, config: &Config) -> Store;
}

impl StoreHints for Store {
    /// The store with each configured repo's environment hints.
    fn with_environment_hints(self, config: &Config) -> Store {
        self.with_hint_inputs(
            config
                .repos
                .iter()
                .map(|(name, repo)| (name.clone(), repo.environment_hints.clone()))
                .collect(),
        )
    }
}

/// Application-owned conversion of configured forms into storage inputs.
pub trait StoreForms {
    fn with_forms(self, config: &Config) -> Store;
}

impl StoreForms for Store {
    /// The store with validated forms, pipeline choices and split limits from config.
    fn with_forms(self, config: &Config) -> Store {
        self.with_form_inputs(FormInputs {
            loaded: config.pipelines.clone(),
            pipelines: config
                .repos
                .iter()
                .map(|(name, repo)| (name.clone(), repo.pipeline.clone()))
                .collect(),
            split_lines: config
                .repos
                .iter()
                .map(|(name, repo)| (name.clone(), repo.split_lines))
                .collect(),
        })
    }
}
