//! yardd's round over the skills pack (`docs/design/skills.md`): it reads
//! the default branch at start, at a config reload and every five minutes,
//! and tells the role in `alerts.host` when that has failed for an hour.
//!
//! Holds: the round, the token it fetches with and the alert. What is read
//! and kept belongs to `src/skills.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::Shared;
use super::daemon::named_thread;
use crate::StoreConfig;
use crate::cli::{live_git, live_github};
use crate::config::{Config, Live};
use crate::ports::clock::Clock;
use crate::ports::git::live::LiveGit;
use crate::skills::{Pack, State};
use crate::store::{NewPost, PostKind, Store};

const EVERY: Duration = Duration::from_secs(5 * 60);

/// How long fetches fail before the role in `alerts.host` is told.
const ALERT_AFTER_MS: i64 = 60 * 60 * 1000;

type Source = dyn Fn(&Config, &Pack) -> Result<(LiveGit, String), String> + Send;

pub(crate) struct Refresher {
    pub(crate) config: Live,
    pub(crate) clock: Arc<dyn Clock>,
    /// The git to fetch a pack with, and its address.
    pub(crate) source: Box<Source>,
}

/// Start the round: its own function so `main`'s frame stays small (t-470).
pub(super) fn start(current: &Live, yard: &Path, clock: &Arc<dyn Clock>, shared: &Arc<Shared>) {
    let (yard, tokens): (PathBuf, _) = (yard.to_path_buf(), shared.clone());
    let refresher = Refresher {
        config: current.clone(),
        clock: clock.clone(),
        source: Box::new(move |config, pack| from_github(config, pack, &yard, &tokens)),
    };
    let shared = shared.clone();
    named_thread("skills", move || {
        loop {
            // Taken before the read, so a reload during it starts another.
            shared.skills_wake.take();
            {
                let _cpu = shared.work.cpu_span("skills refresh");
                refresher.round();
            }
            shared.skills_wake.wait(EVERY);
        }
    });
}

/// A token that only reads the pack's repo, held by the one git process.
fn from_github(
    config: &Config,
    pack: &Pack,
    yard: &Path,
    shared: &Shared,
) -> Result<(LiveGit, String), String> {
    // Neither adapter's base branch is used: the pack is read at its own
    // repo's default branch.
    let base = crate::config::Repo::unnamed().base_branch;
    let token = live_github(config, &base, &shared.tokens)
        .map_err(|error| error.to_string())?
        .with_actor(crate::store::YARDD.to_string())
        .scoped_token(&pack.repo, &json!({"contents": "read"}))
        .map_err(|error| error.to_string())?;
    let git = fetcher(live_git(config, yard, &base), pack, token.token);
    Ok((git, format!("https://github.com/{}.git", pack.repo)))
}

/// The pack's git, with the credential helper of yardd's own (`wired`), which
/// answers with `token`.
fn fetcher(wired: LiveGit, pack: &Pack, token: String) -> LiveGit {
    let mut git = pack.git();
    git.credential_config = wired.credential_config;
    git.yard = wired.yard;
    git.github_token = Some(token);
    git
}

impl Refresher {
    /// Read the pack once, if `[skills]` names one.
    pub(crate) fn round(&self) {
        let config = self.config.get();
        let Some(pack) = Pack::of(&config) else {
            return;
        };
        let read = pack
            .refresh(|| (self.source)(&config, &pack), self.clock.now())
            .and_then(|state| self.alert(&config, &pack, state));
        if let Err(error) = read {
            eprintln!("yardd: skills pack: {error}");
        }
    }

    fn alert(&self, config: &Config, pack: &Pack, state: State) -> Result<(), String> {
        let Some(failing) = &state.failing else {
            return Ok(());
        };
        if failing.alerted || self.clock.now().0 - failing.since.0 < ALERT_AFTER_MS {
            return Ok(());
        }
        let store = Store::open_configured(config, self.clock.clone())
            .map_err(|error| error.to_string())?;
        let served = match &state.index {
            Some(index) => format!("Roles still get version {}.", index.version),
            None => "It has never been read, so roles get no skills.".to_string(),
        };
        // The headline and three lines fit yardd's template (console-api.md);
        // the rest is the post's detail.
        let body = format!(
            "The skills pack could not be read for an hour\n\n{served}\n\
             yardd tries again every 5 minutes. `yard skill list` says when it last worked.\n\
             It needs the agents GitHub App to read that repo's contents.\n\n\
             Pack: {}\nThe last try said: {}",
            pack.repo, failing.why
        );
        for to in config.alerts.host.names() {
            store
                .new_post(&NewPost {
                    sender: "yardd".to_string(),
                    addressee: Some(to.clone()),
                    kind: PostKind::Alert,
                    ticket: None,
                    reply_to: None,
                    body: body.clone(),
                })
                .map_err(|error| error.to_string())?;
        }
        pack.alerted(state)
    }
}

#[cfg(test)]
mod tests;
