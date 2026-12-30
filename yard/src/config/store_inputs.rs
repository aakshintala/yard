//! Yard-side conversion of configuration into passive storage inputs.
//! Compatibility Store builders stay here; SQL checks and backfills stay in store.

use super::Config;
use crate::store::{FormInputs, Store};

impl Store {
    /// The store with each configured repo's environment hints.
    pub(crate) fn with_environment_hints(self, config: &Config) -> Store {
        self.with_hint_inputs(
            config
                .repos
                .iter()
                .map(|(name, repo)| (name.clone(), repo.environment_hints.clone()))
                .collect(),
        )
    }

    /// The store with validated forms, pipeline choices and split limits from config.
    pub fn with_forms(self, config: &Config) -> Store {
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
