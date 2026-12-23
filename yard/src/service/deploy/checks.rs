//! What `yard deploy start` and `rollback` both refuse (docs/design/worker.md,
//! section 9a), and the record both begin with.
//!
//! Holds: a deploy that already runs, a review worker, the hosts left out and
//! those not connected, more than one served repo, and changed units.
//!
//! Edit it for: A refusal that holds for a deploy and for a rollback.

use crate::cli::CliError;
use crate::config::Config;
use crate::service::deploy_pick::repo_of;
use crate::service::{Lanes, Shared};
use crate::store::{Deploy, Store, StoreError};

/// What a deploy does not install, so a hand step does when one differs: the
/// units, the plists, and the helper with the installer that writes its
/// config.
const BY_HAND: [&str; 4] = [
    "yard/deploy/systemd",
    "yard/deploy/launchd",
    "yard/deploy/yard-update.py",
    "yard/deploy/install-update-helper.sh",
];

/// One command's checks, with what it was given.
pub(super) struct Checks<'a> {
    /// `start` or `rollback`, which each refusal opens with.
    pub command: &'static str,
    pub config: &'a Config,
    pub store: &'a Store,
    pub shared: &'a Shared,
    pub lanes: &'a dyn Lanes,
    /// The hosts to leave out.
    pub without: &'a [String],
    /// Whether the hand step for changed units is done.
    pub units_by_hand: bool,
}

/// How a deploy is recorded: [`Store::begin_deploy_without`] or
/// [`Store::begin_rollback`].
type Begin = fn(&Store, &str, &[String], &[String]) -> Result<Option<Deploy>, StoreError>;

impl Checks<'_> {
    pub(super) fn refused(&self, why: impl std::fmt::Display) -> CliError {
        CliError::Service(format!("deploy {}: {why}", self.command))
    }

    fn runs_already(&self, deploy: &Deploy) -> CliError {
        let what = match deploy.rollback {
            true => format!("as {}", deploy.what()),
            false => format!("of {}", deploy.commit),
        };
        self.refused(format!(
            "{} already runs, {what}: `yard deploy status` shows it",
            deploy.name()
        ))
    }

    /// Refuse while a deploy runs, with a review worker, and for the hosts.
    pub(super) fn ready(&self) -> Result<(), CliError> {
        if let Some(deploy) = self.store.deploy()? {
            return Err(self.runs_already(&deploy));
        }
        if let Some(trace) = self.store.review_worker_traces()? {
            return Err(self.refused(format!(
                "deploys do not cover the review worker yet, and this yardd has one ({trace}): \
                 use the hand steps of deploy/INSTALL.md, Upgrade"
            )));
        }
        self.hosts()
    }

    /// The one repo served, which is then yard's.
    pub(super) fn repo(&self) -> Result<String, CliError> {
        repo_of(self.config, None).map_err(|_| {
            self.refused(
                "yardd serves more than one repo, and a deploy cannot tell which is yard's: use \
                 the hand steps of deploy/INSTALL.md, Upgrade",
            )
        })
    }

    /// Record the deploy of `sha` at its first step.
    pub(super) fn begin(&self, sha: &str, begin: Begin) -> Result<Deploy, CliError> {
        let hosts: Vec<String> = self.config.hosts.keys().cloned().collect();
        if let Some(deploy) = begin(self.store, sha, &hosts, self.without)? {
            return Ok(deploy);
        }
        Err(match self.store.deploy()? {
            Some(deploy) => self.runs_already(&deploy),
            None => self.refused("another deploy ran meanwhile: try again"),
        })
    }

    /// Refuse a host left out that no deploy could leave out, and a host of the
    /// deploy whose worker is not connected.
    fn hosts(&self) -> Result<(), CliError> {
        let (config, shared, without) = (self.config, self.shared, self.without);
        let own = &config.service.host;
        for host in without {
            if !config.hosts.contains_key(host) {
                return Err(self.refused(format!("{host} is not in yardd's [hosts]")));
            }
            if host == own {
                return Err(self.refused(format!(
                    "{host} is yardd's own host, which no deploy can leave out"
                )));
            }
            if !config.remote(host) {
                return Err(self.refused(format!("{host} runs no worker to leave out")));
            }
        }
        let (_, down) = crate::service::daemon::workers_up(config, shared);
        if let Some(host) = down.iter().find(|host| !without.contains(host)) {
            return Err(self.refused(format!(
                "the worker on {host} is not connected: `--without {host}` leaves it out"
            )));
        }
        Ok(())
    }

    /// Refuse a commit that changes what a deploy does not install. Every
    /// connected worker is of yardd's build, so one comparison is every host's.
    pub(super) fn units(
        &self,
        repo: &str,
        running: Option<&str>,
        sha: &str,
    ) -> Result<(), CliError> {
        if self.units_by_hand {
            return Ok(());
        }
        let then = "do the hand step in deploy/INSTALL.md, Upgrade, on each host, then add \
                    `--units-by-hand`";
        let Some(running) = running else {
            return Err(self.refused(format!(
                "yardd's build names no commit, so its units cannot be compared: {then}"
            )));
        };
        let differ = self.lanes.paths_between(repo, running, sha, &BY_HAND)?;
        if differ.is_empty() {
            return Ok(());
        }
        Err(self.refused(format!(
            "a deploy does not install these, and they differ from the running build: {}. {then}",
            differ.join(", ")
        )))
    }
}
