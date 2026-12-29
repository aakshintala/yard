//! yardd's run of a deploy (docs/design/worker.md, section 9a): the steps
//! from the fetch on every host to the caps restored, each recorded before
//! it starts, so a yardd that restarts goes on from the one it was in.
//!
//! Holds: the engine, its limits, and the posts on a deploy that failed
//! before anything changed and on one that is done. What the updater's
//! result means is [`super::Watch`]'s; the order that brings a lane host to
//! yardd's build is `helpers`'.
//!
//! Edit it for: What a step of a deploy does or waits for.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use crate::config::{Config, Live};
use crate::dispatcher::apply_caps;
use crate::ports::PortError;
use crate::ports::clock::Clock;
use crate::ports::job_runner::JobKind;
use crate::service::Shared;
use crate::service::deploy::Helpers;
use crate::store::{
    Caps, Deploy, DeployEnding, DeployStep, OWNER, REVIEW_WORKER, Store, StoreError, UnfinishedJob,
};
use crate::types::Timestamp;
use crate::update_helper::{ALREADY_STAGED, Action, Answer, OrderKind, UpdateOrder};

/// How often the engine looks at the deploy.
const EVERY: Duration = Duration::from_secs(2);

/// How long the fetch waits for a host whose worker is not connected.
const HOST_GONE: Duration = Duration::from_secs(2 * 60);

/// How long after yardd's own host answered every other host has to be back
/// on the new build.
pub(super) const BACK_WITHIN: Duration = Duration::from_secs(5 * 60);

/// How long the new build's `config check` may take.
const CHECK_LIMIT: Duration = Duration::from_secs(60);

/// Whether the `yard` binary at the path takes this host's config: why not,
/// as an error.
type Check = Box<dyn Fn(&Path) -> Result<(), String> + Send>;

/// What runs a deploy, on a thread of its own.
pub(crate) struct Engine {
    config: Live,
    clock: Arc<dyn Clock>,
    shared: Arc<Shared>,
    check: Check,
    seen: Option<Seen>,
}

/// What this yardd knows of the deploy it runs and the store does not.
struct Seen {
    deploy: i64,
    /// When it first looked, on the clock that never steps back.
    since: Duration,
    /// The hosts that hold the build. A restart asks each again, and each
    /// answers at once.
    fetched: BTreeSet<String>,
}

/// How one host's fetch went.
enum Fetched {
    Yes,
    /// Its worker is not connected.
    Gone,
    No(String),
}

impl Engine {
    /// The engine of a yardd that reads its config at `path`.
    pub(crate) fn new(
        config: Live,
        path: PathBuf,
        clock: Arc<dyn Clock>,
        shared: Arc<Shared>,
    ) -> Engine {
        let check = move |yard: &Path| config_check(yard, &path, CHECK_LIMIT);
        Engine {
            config,
            clock,
            shared,
            check: Box::new(check),
            seen: None,
        }
    }

    /// The same engine with `check` for the new build's `config check`.
    #[cfg(test)]
    pub(crate) fn checking(
        mut self,
        check: impl Fn(&Path) -> Result<(), String> + Send + 'static,
    ) -> Engine {
        self.check = Box::new(check);
        self
    }

    /// Look at the deploy until yardd ends.
    pub(crate) fn run(mut self) {
        let mut store = None;
        loop {
            if store.is_none() {
                match Store::open_configured(&self.config.get(), self.clock.clone()) {
                    Ok(open) => store = Some(open),
                    Err(error) => eprintln!("yardd: deploy: the store did not open: {error}"),
                }
            }
            if let Some(store) = &store
                && let Err(error) = self.turn(store)
            {
                eprintln!("yardd: deploy: {error}");
            }
            std::thread::sleep(EVERY);
        }
    }

    /// Take the deploy that runs, if one does, as far as it goes now. Each
    /// move is recorded by itself, so it can be made again after a restart
    /// at any point.
    pub(crate) fn turn(&mut self, store: &Store) -> Result<(), StoreError> {
        let config = self.config.get();
        let Some(deploy) = store.deploy()? else {
            // The watch may have ended it: its old caps go into force.
            if self.seen.is_some() {
                apply_all(store, &config, &self.shared)?;
                self.shared.wake.raise();
                self.seen = None;
            }
            return Ok(());
        };
        if self
            .seen
            .as_ref()
            .is_none_or(|seen| seen.deploy != deploy.id)
        {
            self.seen = Some(Seen {
                deploy: deploy.id,
                since: self.clock.monotonic(),
                fetched: BTreeSet::new(),
            });
            // A restarted yardd holds no job back before its caps are set.
            if deploy.step > DeployStep::Fetch {
                apply_all(store, &config, &self.shared)?;
            }
        }
        if deploy.step == DeployStep::Caps {
            return self.finish(store, &config, &deploy);
        }
        if deploy.confirmed_at.is_some() {
            store.next_deploy_step(deploy.id, deploy.step, DeployStep::Caps)?;
            return Ok(());
        }
        match deploy.step {
            DeployStep::Fetch if deploy.rollback => self.look_back(store, &config, &deploy),
            DeployStep::Fetch => self.fetch(store, &config, deploy),
            DeployStep::Drain => self.drain(store, &config, &deploy),
            DeployStep::Yardd => self.yardd(store, &deploy),
            DeployStep::Workers => self.workers(store, &config, &deploy),
            DeployStep::Caps => Ok(()),
        }
    }

    /// Have every host fetch the build, and the new build read this host's
    /// config; then begin the drain. Anything refused ends the deploy with
    /// nothing changed.
    fn fetch(
        &mut self,
        store: &Store,
        config: &Config,
        mut deploy: Deploy,
    ) -> Result<(), StoreError> {
        // One id for every host, and the same after a restart.
        if deploy.request == 0 {
            store.deploy_request(deploy.id)?;
            let Some(now) = store.deploy()?.filter(|now| now.id == deploy.id) else {
                return Ok(());
            };
            deploy = now;
        }
        let Some(seen) = self.seen.as_mut() else {
            return Ok(());
        };
        let mut hosts = vec![config.service.host.clone()];
        hosts.extend(others(config, &deploy));
        hosts.retain(|host| !seen.fetched.contains(host));
        let asked = fetch_on(&self.shared, config, &deploy, &hosts);
        // A stop may have come while the hosts were downloading.
        if store
            .deploy()?
            .is_none_or(|now| now.id != deploy.id || now.step != DeployStep::Fetch)
        {
            return Ok(());
        }
        let waited = self.clock.monotonic().saturating_sub(seen.since);
        let (mut why, mut gone) = (Vec::new(), false);
        for (host, fetched) in asked {
            match fetched {
                Fetched::Yes => {
                    seen.fetched.insert(host);
                }
                Fetched::Gone if waited < HOST_GONE => gone = true,
                Fetched::Gone => why.push(format!(
                    "{} has no worker connected; `--without {host}` leaves it out",
                    crate::config::shown_host(&host)
                )),
                Fetched::No(reason) => {
                    why.push(format!(
                        "{host} did not fetch the build: {reason}",
                        host = crate::config::shown_host(&host)
                    ));
                }
            }
        }
        if !why.is_empty() {
            return self.fail(store, config, &deploy, &why.join("\n\n"));
        }
        if gone {
            return Ok(());
        }
        let yard = self
            .shared
            .helpers
            .own()
            .dir
            .join("builds")
            .join(&deploy.commit)
            .join("yard");
        if let Err(reason) = (self.check)(&yard) {
            let why = format!("The new build's `config check` refuses the config: {reason}");
            return self.fail(store, config, &deploy, &why);
        }
        self.begin_drain(store, config, &deploy)
    }

    /// A rollback's first step: have the older build read this host's config,
    /// then begin the drain. Nothing is fetched: each host's helper keeps the
    /// build before, and refuses to fetch one that main has long left behind.
    fn look_back(&self, store: &Store, config: &Config, deploy: &Deploy) -> Result<(), StoreError> {
        let why = match self.shared.helpers.build_before() {
            Err(error) => format!("The update helper's `state.json` cannot be read: {error}"),
            Ok(Some(before)) if before.commit == deploy.commit => match (self.check)(&before.cli) {
                Ok(()) => return self.begin_drain(store, config, deploy),
                Err(reason) => {
                    format!("The older build's `config check` refuses the config: {reason}")
                }
            },
            Ok(_) => "The update helper on yardd's host no longer keeps that build.".to_string(),
        };
        self.fail(store, config, deploy, &why)
    }

    /// Record the drain with the caps from before it, and put it in force.
    fn begin_drain(
        &self,
        store: &Store,
        config: &Config,
        deploy: &Deploy,
    ) -> Result<(), StoreError> {
        let caps: Vec<(String, Caps)> = config
            .hosts
            .iter()
            .map(|(name, host)| {
                let caps = Caps {
                    lanes: host.lanes,
                    builds: host.builds,
                };
                (name.clone(), caps)
            })
            .collect();
        if store.begin_drain(deploy.id, &caps)? {
            eprintln!("yardd: {} drains every host", deploy.name());
        }
        apply_all(store, config, &self.shared)
    }

    /// End a deploy that changed nothing yet, and tell the chief why.
    fn fail(
        &self,
        store: &Store,
        config: &Config,
        deploy: &Deploy,
        why: &str,
    ) -> Result<(), StoreError> {
        let body = format!(
            "{} failed: nothing was changed\n\n{why}\n\n\
             Every host is on its old build with its old caps, and work went on.\n\n\
             It was {}.",
            deploy.name(),
            deploy.what(),
        );
        eprintln!("yardd: {} failed in its fetch", deploy.name());
        end_and_tell(store, config, deploy, "failed", body)?;
        Ok(())
    }

    /// Wait for the jobs that run, up to the config's limit, then go on to
    /// yardd's own host.
    fn drain(&self, store: &Store, config: &Config, deploy: &Deploy) -> Result<(), StoreError> {
        if running_jobs(store, config, &self.shared, deploy)?.is_empty()
            || self.clock.now() >= drained_by(config, deploy)
        {
            store.next_deploy_step(deploy.id, DeployStep::Drain, DeployStep::Yardd)?;
        }
        Ok(())
    }

    /// Ask this host's helper for the install, or for the build before in a
    /// rollback, which ends this yardd; or, as the yardd it started, go on to
    /// the workers.
    fn yardd(&self, store: &Store, deploy: &Deploy) -> Result<(), StoreError> {
        if deploy.rollback && self.answer_of(deploy).is_none() {
            // A rollback asks the helper for nothing before this, so an answer
            // to another deploy says that nothing was done for this one.
            if self.shared.helpers.own_answer().is_ok() {
                self.ask_own(
                    &deploy.request_id(),
                    &Action::Previous {
                        commit: deploy.commit.clone(),
                        review_left_out: deploy.without.iter().any(|left| left == REVIEW_WORKER),
                    },
                );
            }
            return Ok(());
        }
        // With no answer to read, an install may have been done and undone:
        // nothing is asked then, and the watch tells the chief.
        let Some(last) = self.answer_of(deploy) else {
            return Ok(());
        };
        let request = deploy.request_id();
        let asked = last.id.as_deref() == Some(request.as_str());
        // Only while its last word is the fetch: a restored store still says
        // this step, and must not install the build again.
        if !asked && last.action.as_deref() == Some("fetch") {
            self.ask_own(
                &request,
                &Action::Install {
                    commit: deploy.commit.clone(),
                    review_left_out: deploy.without.iter().any(|left| left == REVIEW_WORKER),
                },
            );
        }
        let ours = self
            .shared
            .helpers
            .build()
            .is_some_and(|build| deploy.commit.starts_with(&build));
        if asked && last.outcome == "answering" && ours {
            store.next_deploy_step(deploy.id, DeployStep::Yardd, DeployStep::Workers)?;
        }
        Ok(())
    }

    /// Keep the build once every host is back on it, or undo it everywhere
    /// when one is not in time. Each host's helper is asked how its install
    /// ended on a thread of its own, so the limit holds while one works.
    fn workers(&self, store: &Store, config: &Config, deploy: &Deploy) -> Result<(), StoreError> {
        let Some(last) = self
            .answer_of(deploy)
            .filter(|last| last.outcome == "answering")
        else {
            return Ok(());
        };
        let mut deploy = deploy.clone();
        if deploy.ending.is_none() {
            for host in others(config, &deploy) {
                Helpers::ask_install(&self.shared, config, store, &host)?;
            }
            let missing = not_back(config, &self.shared, &deploy);
            let ending = if missing.is_empty() {
                DeployEnding::Keep
            } else if self.clock.now() >= back_by(&deploy) {
                // The restored store has no record of this, so the log has.
                eprintln!(
                    "yardd: {} is undone on every host: it still waited for {}",
                    deploy.name(),
                    missing.join(", ")
                );
                DeployEnding::Undo
            } else {
                return Ok(());
            };
            if !store.choose_ending(deploy.id, ending)? {
                return Ok(());
            }
            let Some(now) = store.deploy()?.filter(|now| now.id == deploy.id) else {
                return Ok(());
            };
            deploy = now;
        }
        let request = deploy.request_id();
        if last.id.as_deref() != Some(request.as_str()) {
            match deploy.ending {
                Some(DeployEnding::Keep) => self.ask_own(&request, &Action::Keep),
                Some(DeployEnding::Undo) => self.ask_own(&request, &Action::Undo),
                None => {}
            }
        }
        Ok(())
    }

    /// End a deploy whose build is kept: the caps go back and the chief gets
    /// the result.
    fn finish(&self, store: &Store, config: &Config, deploy: &Deploy) -> Result<(), StoreError> {
        let now = self.clock.now();
        let prefix = format!("{}-", deploy.name());
        let missing_reports = if deploy.without.iter().any(|left| left == REVIEW_WORKER) {
            others(config, deploy)
                .into_iter()
                .filter(|host| !self.shared.helpers.reported_install(&prefix, host))
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        // After a restart, workers can re-register their helper's existing
        // result. Give them a bounded chance before posting without it.
        if !missing_reports.is_empty()
            && deploy
                .step_at
                .is_some_and(|at| now.0.saturating_sub(at.0) < 120_000)
        {
            return Ok(());
        }
        let paused = deploy
            .drained_at
            .map_or(0, |since| now.0.saturating_sub(since.0) / 60_000);
        let left_out = match deploy.without.is_empty() {
            true => "No host was left out.".to_string(),
            false => format!(
                "Left out: {}. Each takes no jobs until its worker connects and gets this build.",
                deploy.without.join(", ")
            ),
        };
        let mut warnings = self.shared.helpers.warnings(&prefix);
        warnings.extend(missing_reports.into_iter().map(|host| {
            (
                host,
                "the update helper's final report is unavailable".to_string(),
            )
        }));
        if let Some(reason) = self
            .answer_of(deploy)
            .filter(|answer| answer.outcome == "installed")
            .and_then(|answer| answer.reason)
            .filter(|reason| !reason.is_empty())
        {
            warnings.push((config.service.host.clone(), reason));
        }
        let warnings = if warnings.is_empty() {
            String::new()
        } else {
            format!(
                "\n\n{}",
                warnings
                    .into_iter()
                    .map(|(host, reason)| format!(
                        "{host}: {reason}",
                        host = crate::config::shown_host(&host)
                    ))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        };
        let body = format!(
            "{} is done: every host in it runs the {} build\n\n{left_out}{warnings}\n\n\
             The factory was paused for {paused} minutes; the caps are back.\n\n\
             It was {}.",
            deploy.name(),
            if deploy.rollback { "older" } else { "new" },
            deploy.what(),
        );
        if end_and_tell(store, config, deploy, "done", body)? {
            eprintln!("yardd: {} is done", deploy.name());
        }
        apply_all(store, config, &self.shared)?;
        self.shared.wake.raise();
        Ok(())
    }

    /// The last answer of this host's helper, when it is to a request of
    /// `deploy`.
    fn answer_of(&self, deploy: &Deploy) -> Option<Answer> {
        let prefix = format!("{}-", deploy.name());
        let last = self.shared.helpers.own_answer().ok()?;
        last.id.as_deref()?.starts_with(&prefix).then_some(last)
    }

    /// Ask this host's helper; the next turn asks again when it did not
    /// take it.
    fn ask_own(&self, request: &str, action: &Action) {
        if let Err(error) = self.shared.helpers.request_own(request, action) {
            eprintln!("yardd: {request}: {error}");
        }
    }
}

/// End `deploy` with `outcome` and tell the chief, or the owner with none,
/// in one transaction. `false`, and nothing said, when it had ended.
fn end_and_tell(
    store: &Store,
    config: &Config,
    deploy: &Deploy,
    outcome: &str,
    body: String,
) -> Result<bool, StoreError> {
    store.atomically(|| {
        let ended = store.end_deploy(deploy.id, outcome)?;
        if ended {
            store.alert_naming_hosts(config.chief().unwrap_or(OWNER), body)?;
        }
        Ok(ended)
    })
}

/// Put every host's caps in the store into force.
pub(crate) fn apply_all(store: &Store, config: &Config, shared: &Shared) -> Result<(), StoreError> {
    for host in config.hosts.keys() {
        apply_caps(store, config, shared, host)?;
    }
    Ok(())
}

/// The hosts of `deploy` that run a worker, but yardd's own: its helper is
/// asked here, not through a worker.
pub(super) fn others(config: &Config, deploy: &Deploy) -> Vec<String> {
    in_deploy(config, deploy)
        .into_iter()
        .filter(|host| *host != config.service.host)
        .collect()
}

/// The hosts of `deploy` whose worker must be on its build. One added to the
/// config since the start is not in it.
fn in_deploy(config: &Config, deploy: &Deploy) -> Vec<String> {
    config
        .hosts
        .keys()
        .filter(|host| {
            config.remote(host) && deploy.caps.contains_key(*host) && !deploy.without.contains(host)
        })
        .cloned()
        .collect()
}

/// What the workers step of `deploy` waits for, a line for each host not back
/// yet. A host is back once its worker is connected, which yardd allows only
/// on its own build, and its helper says the install ended well: the helper
/// puts the old build back when the worker or the runner does not stay up.
/// yardd's own host has only its worker to wait for here, since its helper's
/// answer is what began the step. The review worker has no helper to ask:
/// its services are those of the host it runs on, so only its worker is
/// waited for.
pub(super) fn not_back(config: &Config, shared: &Shared, deploy: &Deploy) -> Vec<String> {
    let request = deploy.request_id();
    let review = (deploy.caps.contains_key(REVIEW_WORKER)
        && !deploy.without.iter().any(|left| left == REVIEW_WORKER)
        && shared.workers.get(REVIEW_WORKER).is_none())
    .then(|| format!("{REVIEW_WORKER} to come back on the new build"));
    in_deploy(config, deploy)
        .into_iter()
        .filter_map(|host| {
            if shared.workers.get(&host).is_none() {
                return Some(format!(
                    "{host} to come back on the new build",
                    host = crate::config::shown_host(&host)
                ));
            }
            if host == config.service.host {
                return None;
            }
            match shared.helpers.install_on(&request, &host) {
                Some(last) if last.outcome == "installed" => None,
                Some(last) => Some(format!(
                    "{host} to install the new build, which its update helper ended as `{}`: {}",
                    last.outcome,
                    last.why(),
                    host = crate::config::shown_host(&host)
                )),
                None => Some(format!(
                    "the update helper on {host} to say that the new build is installed",
                    host = crate::config::shown_host(&host)
                )),
            }
        })
        .chain(review)
        .collect()
}

/// The jobs the drain waits on, each with its host: those started and not
/// ended. A job counts from when it holds its slot, because its handle is
/// recorded only some time after its start; a queued one has neither. One
/// whose worker, its host's or the review worker, is left out and not
/// connected cannot be waited on. A check is never waited on: it runs on
/// through the restart, and the new build collects its result (t-2330).
pub(super) fn running_jobs(
    store: &Store,
    config: &Config,
    shared: &Shared,
    deploy: &Deploy,
) -> Result<Vec<(String, UnfinishedJob)>, StoreError> {
    // A review may hold its slot on another host than its run's.
    let slots: Vec<_> = config
        .hosts
        .keys()
        .map(String::as_str)
        .chain([REVIEW_WORKER])
        .map(|host| shared.slots(host))
        .collect();
    let mut jobs = Vec::new();
    let gone =
        |at: &str| deploy.without.iter().any(|left| left == at) && shared.workers.get(at).is_none();
    for host in config.hosts.keys() {
        let running = store.unfinished_jobs_placed_on(host)?;
        jobs.extend(
            running
                .into_iter()
                .filter(|job| job.kind != JobKind::Check)
                .filter(|job| {
                    !gone(if job.to_review_worker {
                        REVIEW_WORKER
                    } else {
                        host
                    })
                })
                .filter(|job| {
                    job.handle.is_some() || slots.iter().any(|slots| slots.holds(&job.key))
                })
                .map(|job| (host.clone(), job)),
        );
    }
    Ok(jobs)
}

fn after(since: Option<Timestamp>, limit: Duration) -> Timestamp {
    let limit = i64::try_from(limit.as_millis()).unwrap_or(i64::MAX);
    Timestamp(since.map_or(0, |since| since.0).saturating_add(limit))
}

/// When the drain stops waiting.
pub(super) fn drained_by(config: &Config, deploy: &Deploy) -> Timestamp {
    let limit = config.service.deploy_drain_minutes.saturating_mul(60);
    after(deploy.step_at, Duration::from_secs(limit))
}

/// When a host not back on the new build has the deploy undone.
pub(super) fn back_by(deploy: &Deploy) -> Timestamp {
    after(deploy.step_at, BACK_WITHIN)
}

/// Have each of `hosts` fetch `deploy`'s build, all at once, and wait for
/// each one's end.
fn fetch_on(
    shared: &Shared,
    config: &Config,
    deploy: &Deploy,
    hosts: &[String],
) -> Vec<(String, Fetched)> {
    if hosts.is_empty() {
        return Vec::new();
    }
    let token = match shared
        .helpers
        .token(config, &shared.tokens, deploy.own_repo.as_deref())
    {
        Ok(token) => token,
        Err(error) => {
            let why = format!("yardd got no token for the download: {error}");
            return vec![(config.service.host.clone(), Fetched::No(why))];
        }
    };
    let request = deploy.request_id();
    let one = |host: &String| {
        let answer = if *host == config.service.host {
            let action = Action::Fetch {
                commit: deploy.commit.clone(),
                token: token.clone(),
            };
            shared.helpers.own().ask(&request, &action)
        } else {
            let order = UpdateOrder {
                id: request.clone(),
                action: OrderKind::Fetch,
                commit: deploy.commit.clone(),
                token: Some(token.clone()),
                review_left_out: false,
            };
            match shared.helpers.ask_host(&shared.workers, host, &order) {
                Err(PortError::HostDown { .. }) => return Fetched::Gone,
                other => other.map_err(|error| error.to_string()),
            }
        };
        match answer {
            Err(error) => Fetched::No(error),
            Ok(last)
                if last.outcome == "fetched" || last.reason.as_deref() == Some(ALREADY_STAGED) =>
            {
                Fetched::Yes
            }
            Ok(last) => Fetched::No(last.why().to_string()),
        }
    };
    std::thread::scope(|scope| {
        let asked: Vec<_> = hosts
            .iter()
            .map(|host| (host, scope.spawn(|| one(host))))
            .collect();
        asked
            .into_iter()
            .map(|(host, thread)| {
                let fetched = thread
                    .join()
                    .unwrap_or_else(|_| Fetched::No("yardd failed while asking it".to_string()));
                (host.clone(), fetched)
            })
            .collect()
    })
}

/// Run the build's `yard config check` on the config at `path`. Its exit
/// code also says whether a park would go elsewhere under that config, which
/// refuses nothing: the config is taken when the command could read it, and
/// then it prints its result as JSON.
fn config_check(yard: &Path, path: &Path, limit: Duration) -> Result<(), String> {
    let mut child = Command::new(yard)
        .args(["--json", "--config"])
        .arg(path)
        .args(["config", "check"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("it did not start: {error}"))?;
    let (out, err) = (reading(child.stdout.take()), reading(child.stderr.take()));
    let started = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(50)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(match other {
                    Err(error) => format!("it could not be waited for: {error}"),
                    _ => format!("it did not end in {} seconds", limit.as_secs()),
                });
            }
        }
    }
    let text = |thread: std::thread::JoinHandle<Vec<u8>>| thread.join().unwrap_or_default();
    let (out, err) = (text(out), text(err));
    let read = serde_json::from_slice::<serde_json::Value>(&out)
        .is_ok_and(|said| said.get("changed").is_some());
    if read {
        return Ok(());
    }
    let err = String::from_utf8_lossy(&err).trim().to_string();
    Err(match err.is_empty() {
        true => "it gave no reason".to_string(),
        false => err,
    })
}

/// Read `from` to its end on a thread, so a full pipe never holds the child.
fn reading(from: Option<impl std::io::Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut all = Vec::new();
        if let Some(mut from) = from {
            let _ = from.read_to_end(&mut all);
        }
        all
    })
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A `yard` that runs `script`.
    fn yard(dir: &Path, script: &str) -> PathBuf {
        let path = dir.join("yard");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[test]
    fn workers_deadline_keeps_a_reconnected_fallback_but_undoes_a_missing_host() {
        use crate::ports::job_runner::remote::Connection;
        use crate::store::testing::store;
        use crate::testing::TempDir;
        use crate::update_helper::Helper;
        use std::net::{TcpListener, TcpStream};

        for (connected, expected) in [(true, DeployEnding::Keep), (false, DeployEnding::Undo)] {
            let dir = TempDir::new("deploy-run", if connected { "back" } else { "missing" });
            let mut config =
                Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
            let host = config.hosts.keys().next().unwrap().clone();
            config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
            config.service.host = "own-host".to_string();
            let (store, clock) = store();
            let deploy = store
                .begin_deploy("abc123", std::slice::from_ref(&host))
                .unwrap()
                .unwrap();
            store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
            let id = store.deploy_request(deploy.id).unwrap().unwrap();
            let helper = Helper {
                dir: dir.path().to_path_buf(),
                ..Helper::default()
            };
            let answer = |id: &str, action: &str, outcome: &str| {
                serde_json::json!({
                    "id": id, "action": action, "commit": "abc123", "outcome": outcome,
                    "reason": "", "running": "abc123", "from": null, "to": null,
                })
            };
            std::fs::write(
                helper.result_file(),
                answer(&id, "previous", "answering").to_string(),
            )
            .unwrap();
            let shared = Arc::new(Shared::new(1));
            shared.helpers.set(helper, "abc123", "token");
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let mut peer = None;
            if connected {
                let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
                peer = Some(listener.accept().unwrap());
                assert!(
                    shared
                        .workers
                        .insert(Arc::new(Connection::new(&host, stream)))
                );
            }
            let fallback: Answer =
                serde_json::from_value(answer(&format!("{id}-install"), "install", "installed"))
                    .unwrap();
            shared.helpers.registered_install(&host, fallback.clone());
            shared.helpers.registered_install(&host, fallback);
            clock.advance(Duration::from_secs(301));
            let engine = Engine::new(
                Live::from(config.clone()),
                dir.path().join("yard.toml"),
                clock,
                shared,
            );
            engine
                .workers(&store, &config, &store.deploy().unwrap().unwrap())
                .unwrap();
            assert_eq!(store.deploy().unwrap().unwrap().ending, Some(expected));
            drop(peer);
        }
    }

    #[test]
    fn a_config_the_new_build_reads_is_taken_even_when_a_park_moved() {
        let dir = crate::testing::TempDir::new("deploy-run", "check");
        let check = |script: &str, limit| {
            config_check(
                &yard(dir.path(), script),
                Path::new("yard.toml"),
                Duration::from_millis(limit),
            )
        };
        let asked = r#"[ "$*" = "--json --config yard.toml config check" ] || exit 9"#;
        let moved = format!("{asked}\necho '{{\"changed\": [1]}}'\nexit 1");
        assert_eq!(check(&moved, 60_000), Ok(()));
        let refused = check("echo 'unknown key: lanez' >&2\nexit 2", 60_000);
        assert_eq!(refused, Err("unknown key: lanez".to_string()));
        assert!(
            check("exec sleep 60", 50)
                .unwrap_err()
                .contains("did not end")
        );
        let missing = config_check(&dir.path().join("none"), Path::new("x"), CHECK_LIMIT);
        assert!(missing.unwrap_err().contains("did not start"));
    }
}
