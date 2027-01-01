//! What `yard deploy start` and `rollback` both refuse (docs/design/worker.md,
//! section 9a), and the record both begin with.
//!
//! Holds: a deploy that already runs, the hosts left out and those not
//! connected, which rented hosts sleep, when the review worker is one of those hosts, which served repo is
//! yard's, and changed units.
//!
//! Edit it for: A refusal that holds for a deploy and for a rollback.

use std::collections::BTreeSet;

use crate::cli::CliError;
use crate::config::{Config, shown_host};
use crate::dispatcher::sleeping::rented;
use crate::service::{Lanes, Shared};
use crate::store::machine_asks::{ASLEEP, UP};
use crate::store::machines::RentedMachine;
use crate::store::{Deploy, REVIEW_WORKER, Store, StoreError};

/// What a deploy does not install, so a hand step does when one differs: the
/// units, the plists, and the helper with the installer that writes its
/// config.
const BY_HAND: [&str; 4] = [
    "yard/deploy/systemd",
    "yard/deploy/launchd",
    "yard/deploy/yard-update.py",
    "yard/deploy/install-update-helper.sh",
];

/// Whether `worker:review` is one of a deploy's hosts: it has a live token
/// and review trust is on. With trust off yardd refuses its registration, so
/// it could never come back.
pub(super) fn review_worker_counts(store: &Store) -> Result<bool, StoreError> {
    let now = store.now();
    Ok(store.review_trusted()?
        && store
            .tokens_of(REVIEW_WORKER)?
            .iter()
            .any(|token| token.live(now)))
}

/// The hosts whose rented machine sleeps or is on its way there: a deploy
/// leaves them out without anyone naming them, and wakes none.
pub(crate) fn asleep(config: &Config, store: &Store) -> Result<Vec<String>, StoreError> {
    rented_where(config, store, |machine| machine.wanted == ASLEEP)
}

/// The hosts whose rented machine is on its way up: a deploy waits for their
/// workers as for any host's.
fn waking(config: &Config, store: &Store) -> Result<Vec<String>, StoreError> {
    let mut hosts = rented_where(config, store, |machine| {
        machine.wanted == UP && machine.setup_step.is_none() && machine.leaving_step.is_none()
    })?;
    let mut down = BTreeSet::new();
    for host in &hosts {
        if let Some(machine) = store.live_rented_machine(host)?
            && store.machine_watch(machine.id)?.down_since.is_some()
        {
            down.insert(host.clone());
        }
    }
    hosts.retain(|host| !down.contains(host));
    Ok(hosts)
}

/// The rented hosts whose machine `is` what the caller asks.
fn rented_where(
    config: &Config,
    store: &Store,
    is: impl Fn(&RentedMachine) -> bool,
) -> Result<Vec<String>, StoreError> {
    if !config.hosts.values().any(|host| host.rented.is_some()) {
        return Ok(Vec::new());
    }
    let machines = store.live_rented_machines()?;
    let hosts = machines
        .into_iter()
        .filter(|machine| rented(config, &machine.host) && is(machine));
    Ok(hosts.map(|machine| machine.host).collect())
}

/// The line that says which hosts of `deploy` were left out asleep, if any.
pub(super) fn asleep_line(deploy: &Deploy) -> Option<String> {
    (!deploy.asleep.is_empty()).then(|| {
        format!(
            "Asleep, so left out: {}. Each gets this build when it wakes, before it takes work.",
            deploy
                .asleep
                .iter()
                .map(|host| shown_host(host))
                .collect::<Vec<_>>()
                .join(", ")
        )
    })
}

/// The hosts of `deploy` a person left out.
pub(super) fn named(deploy: &Deploy) -> Vec<String> {
    let mut named = deploy.without.clone();
    named.retain(|host| !deploy.asleep.contains(host));
    named
}

/// One command's checks, with what it was given.
pub(super) struct Checks<'a> {
    /// `start` or `rollback`, which each refusal opens with.
    pub(crate) command: &'static str,
    pub(crate) config: &'a Config,
    pub(crate) store: &'a Store,
    pub(crate) shared: &'a Shared,
    pub(crate) lanes: &'a dyn Lanes,
    /// The hosts to leave out.
    pub(crate) without: &'a [String],
    /// Whether the hand step for changed units is done.
    pub(crate) units_by_hand: bool,
}

/// How a deploy is recorded: [`Store::begin_deploy_without`] or
/// [`Store::begin_rollback`].
type Begin =
    fn(&Store, &str, &[String], &[String], Option<&str>) -> Result<Option<Deploy>, StoreError>;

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

    /// Refuse while a deploy runs, and for the hosts.
    pub(super) fn ready(&self) -> Result<(), CliError> {
        if let Some(deploy) = self.store.deploy()? {
            return Err(self.runs_already(&deploy));
        }
        self.hosts()
    }

    /// Refuse what reads yard's own repo while there is no `[github]`.
    fn connected(&self) -> Result<(), CliError> {
        match self.config.github {
            Some(_) => Ok(()),
            None => Err(self.refused(crate::ports::github::NOT_CONNECTED)),
        }
    }

    /// Yard's own repo ([`Config::own_repo`]).
    pub(super) fn repo(&self) -> Result<String, CliError> {
        self.connected()?;
        self.config.own_repo().map(str::to_string).ok_or_else(|| {
            self.refused(
                "yardd serves more than one repo, and none is named as yard's: set [service] \
                 own_repo in yard.toml to yard's own, then run `yard config reload`",
            )
        })
    }

    /// Record the deploy of `sha` at its first step, with yard's own repo when
    /// it is known.
    pub(super) fn begin(&self, sha: &str, begin: Begin) -> Result<Deploy, CliError> {
        let mut hosts: Vec<String> = self.config.hosts.keys().cloned().collect();
        if review_worker_counts(self.store)? {
            hosts.push(REVIEW_WORKER.to_string());
        }
        if let Some(deploy) = begin(
            self.store,
            sha,
            &hosts,
            self.without,
            self.config.own_repo(),
        )? {
            let asleep = asleep(self.config, self.store)?;
            if !self.store.leave_out_asleep(deploy.id, &asleep)? {
                return Ok(deploy);
            }
            return Ok(self.store.deploy()?.unwrap_or(deploy));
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
        let review = review_worker_counts(self.store)?;
        for host in without {
            if host == REVIEW_WORKER {
                if !review {
                    return Err(self.refused(format!(
                        "{host} is not one of the deploy's hosts: that takes a live token and \
                         review trust on"
                    )));
                }
                continue;
            }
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
        let mut away = asleep(config, self.store)?;
        away.extend(waking(config, self.store)?);
        let (_, down) = crate::service::daemon::workers_up(config, shared);
        let review_down = (review && shared.workers.get(REVIEW_WORKER).is_none())
            .then(|| REVIEW_WORKER.to_string());
        if let Some(host) = down
            .iter()
            .chain(&review_down)
            .find(|host| !without.contains(host) && !away.contains(host))
        {
            return Err(self.refused(format!(
                "the worker on {host} is not connected: `--without {host}` leaves it out"
            )));
        }
        Ok(())
    }

    /// Refuse a commit that changes what a deploy does not install. Every
    /// connected worker is of yardd's build, so one comparison is every host's.
    /// It is made in yard's own repo; with none known, only the hand step
    /// passes.
    pub(super) fn units(
        &self,
        repo: Option<&str>,
        running: Option<&str>,
        sha: &str,
    ) -> Result<(), CliError> {
        if self.units_by_hand {
            return Ok(());
        }
        let then = "do the hand step in deploy/INSTALL.md, Upgrade, on each host, then add \
                    `--units-by-hand`";
        self.connected()?;
        let Some(running) = running else {
            return Err(self.refused(format!(
                "yardd's build names no commit, so its units cannot be compared: {then}"
            )));
        };
        let Some(repo) = repo else {
            return Err(self.refused(format!(
                "yardd serves more than one repo and [service] own_repo in yard.toml names \
                 none, so its units cannot be compared: {then}"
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
