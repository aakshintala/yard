//! What setting up a rented machine needs of the running `yardd`: its commit,
//! its git address, tokens that only read a repo, and a build slot on the
//! new host (machines.md section 2).
//!
//! Edit it for: where those come from. What is done with them is in
//! `machines/pass/setting_up.rs`.

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::cli::live_github;
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::git::live::host_email;
use crate::ports::rental::Failure;
use crate::service::Shared;
use crate::service::gate::Need;
use crate::worker::protocol::{COMMIT, CacheCall, Message};

use super::pass::SettingUp;

/// How long the check waits for a build slot, and then for the worker.
const SLOT_WAIT: Duration = Duration::from_secs(30);

pub(crate) fn live(shared: &Arc<Shared>) -> SettingUp {
    let tokens = shared.clone();
    SettingUp {
        commit: COMMIT,
        email: Box::new(host_email),
        token: Box::new(move |config, repo, reads| read_token(config, &tokens, repo, reads)),
        slot: Box::new(run_slot),
    }
}

fn read_token(
    config: &Config,
    shared: &Shared,
    repo: &str,
    reads: &Value,
) -> Result<String, Failure> {
    let base = crate::config::Repo::unnamed().base_branch;
    live_github(config, &base, &shared.tokens)
        .map_err(|error| Failure::Refused(error.to_string()))?
        .with_actor(crate::store::YARDD.to_string())
        .scoped_token(repo, reads)
        .map(|token| token.token)
        .map_err(|error| match error {
            PortError::RateLimited { wait, .. } => Failure::Busy(Some(wait.as_secs())),
            error => Failure::Refused(error.to_string()),
        })
}

/// Take a build slot on `host`, have its worker answer while it is held, and
/// free it.
fn run_slot(config: &Config, shared: &Shared, host: &str) -> Result<(), String> {
    let worker = shared.workers.get(host).ok_or("its worker left")?;
    let need = Need {
        repo: config.own_repo().unwrap_or_default().to_string(),
        ..Need::default()
    };
    let slots = shared.slots(host);
    let key = format!("setup:{host}");
    let held = slots.take(&key, SLOT_WAIT, &need);
    let answer = held.map_err(|held| held.to_string()).and_then(|_| {
        let call = CacheCall::SlotDirs;
        match worker.call_within("cache", SLOT_WAIT, |id| Message::Cache { id, call }) {
            Ok(Message::Reply { .. }) => Ok(()),
            Ok(_) => Err("its worker gave no answer to a build slot".into()),
            Err(error) => Err(error.to_string()),
        }
    });
    slots.free_key(&key);
    answer
}
