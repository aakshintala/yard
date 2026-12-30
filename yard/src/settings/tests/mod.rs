//! Shared settings test fixtures; edit when a settings test needs a common fixture.

use super::*;
use crate::ports::job_runner::JobKind;
use crate::store::ADMIN;
use crate::store::testing::store;
use std::path::Path;

/// The example file, with `extra` appended.
fn file(extra: &str) -> Config {
    let text =
        crate::config::testing::own_roles(&(crate::config::testing::full("yard.db") + extra));
    Config::parse(&text, Path::new("/srv/yard")).unwrap()
}

const CONSOLE_TABLE: &str = "\n[console]\nlisten = \"127.0.0.1:7878\"\n";

const POOL: &str = "\n[[models.pool]]\nmodel = \"model-b\"\neffort = \"high\"\n\
                    family = \"family-b\"\n\n[[models.pool]]\nmodel = \"claude-x\"\n\
                    family = \"family-c\"\nprovider = \"claude\"\n\n\
                    [[models.pool]]\nmodel = \"model-a\"\nfamily = \"family-a\"\n";

fn refusal(result: Result<SettingEvent, StoreError>) -> String {
    match result {
        Err(StoreError::SettingRefused(why)) => why,
        other => panic!("not refused: {other:?}"),
    }
}

fn names(config: &Config, kind: JobKind, tier: Tier) -> Vec<String> {
    crate::cli::models(&config.models)[&(kind, tier)]
        .iter()
        .map(|entry| entry.model.clone())
        .collect()
}

mod force;
mod keys;
mod opening;
mod set;
mod view;
