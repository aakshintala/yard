//! Yard-side conversion of configuration into passive storage inputs.
//! Compatibility Store builders and the role mapping stay here; opening a
//! configured store is in `settings/opening.rs`; SQL checks and backfills stay in store.

use super::Config;
use crate::store::{FormInputs, RoleMapping, Store};

impl Config {
    /// The account mapping of role `name`, as a role route is held to it.
    pub(crate) fn role_mapping(&self, name: &str) -> RoleMapping {
        let role = self.role(name);
        RoleMapping {
            runner: role
                .runner_socket()
                .map(|path| path.to_string_lossy().into_owned()),
            account: role.account,
            granted: self.grants(name).is_some(),
        }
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
