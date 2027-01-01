//! yardd's half of the update helpers' use (docs/design/worker.md, section
//! 9a): what it asks of its own host's helper, what it orders of a lane
//! host's through its worker, and the build it names when it refuses a
//! worker for its build.
//!
//! Holds: those requests, how each lane host's install in the running deploy
//! ended, how the update of each refused host stands, the choice of the build to name, and the chief's post on a host
//! whose helper could not bring it there. Nothing here starts
//! a deploy or moves one on: `run` does.
//!
//! Edit it for: What yardd asks of a helper. The files a helper reads and
//! writes are `update_helper`'s.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::json;

use crate::cli::live_github;
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::github::live::TokenCache;
use crate::ports::job_runner::LaneToken;
use crate::ports::job_runner::remote::Workers;
use crate::service::Shared;
use crate::service::deploy_pick::running_build;
use crate::store::{DeployStep, OWNER, REVIEW_WORKER, Store, StoreError, YARDD};
use crate::update_helper::{
    Action, Answer, BuildBefore, Helper, OrderKind, UNANSWERED, UpdateOrder,
};
use crate::worker::protocol::Message;

/// What yardd keeps to use the hosts' update helpers.
pub(crate) struct Helpers {
    inner: Mutex<Inner>,
}

struct Inner {
    /// The helper of yardd's own host.
    own: Helper,
    /// The build this yardd is of ([`running_build`]).
    build: Option<String>,
    /// How an order's install ended on each lane host, by the order's id and
    /// the host; `None` while its helper is asked. A restarted yardd asks
    /// again, and each helper answers at once if it has ended.
    installs: BTreeMap<(String, String), Option<Answer>>,
    /// How yardd stood with each host whose worker it refused for its build
    /// and has not taken since. Not kept: a restarted yardd asks once more.
    updates: BTreeMap<String, HostUpdate>,
    /// The repo the last token was for.
    #[cfg(test)]
    asked_for: Option<String>,
    /// The token a test's fetches carry; none asks GitHub for one.
    #[cfg(test)]
    token: Option<String>,
}

impl Default for Helpers {
    fn default() -> Helpers {
        Helpers {
            inner: Mutex::new(Inner {
                own: own_helper(),
                build: running_build().map(str::to_string),
                installs: BTreeMap::new(),
                updates: BTreeMap::new(),
                #[cfg(test)]
                asked_for: None,
                #[cfg(test)]
                token: None,
            }),
        }
    }
}

/// The helper of yardd's own host: in the folder of [`super::result_file`],
/// so a yardd the restart suite starts leaves the host's own alone.
fn own_helper() -> Helper {
    let mut own = Helper::default();
    if let Some(dir) = super::result_file().parent() {
        own.dir = dir.to_path_buf();
    }
    own
}

/// Whether a host refused for its build is still to be brought to yardd's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostUpdate {
    /// Its helper has the order, or gets one once the deploy that runs ends.
    Going,
    /// Its helper could not, or yardd has no build to name to it: it stays
    /// out until a person or the next deploy changes that.
    Failed,
}

/// What a worker's last answer means for the order yardd would give it.
enum Standing {
    /// The order is still to be done, or not done to its end.
    Open,
    /// The helper never answered it: the chief hears, and it is given again.
    Unanswered(String),
    /// It ended, and the worker is still of another build.
    Ended(String),
}

fn standing(order: &UpdateOrder, last: Option<&Answer>) -> Standing {
    let Some(last) = last.filter(|last| order.is_of(last)) else {
        return Standing::Open;
    };
    if last.outcome == UNANSWERED {
        return Standing::Unanswered(last.why().to_string());
    }
    match order.next(Some(last)) {
        Ok(None) if last.outcome == "installed" => Standing::Ended(
            "it says the build is installed, but the worker still runs another".to_string(),
        ),
        Ok(None) => Standing::Ended(last.why().to_string()),
        // An error is a fetch with no token yet: it is still to be done.
        _ => Standing::Open,
    }
}

impl Helpers {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// As a yardd of `build` on the host of the helper `own`, whose fetches
    /// carry `token`.
    #[cfg(test)]
    pub(crate) fn set(&self, own: Helper, build: &str, token: &str) {
        let mut inner = self.lock();
        inner.own = own;
        inner.build = Some(build.to_string());
        inner.token = Some(token.to_string());
    }

    /// The helper of yardd's own host.
    pub(crate) fn own(&self) -> Helper {
        self.lock().own.clone()
    }

    /// The build this yardd is of, as [`running_build`] names it.
    pub(crate) fn build(&self) -> Option<String> {
        self.lock().build.clone()
    }

    /// Ask yardd's own host's helper for `action` under `request`, an id the
    /// store already holds, so a yardd that starts meanwhile knows which
    /// answer it waits for. Nothing waits here: an install ends this
    /// process. A refused `previous` has no fallback on this host: an
    /// install would keep a store the old build may refuse. [`super::Watch`]
    /// ends the deploy instead.
    pub(crate) fn request_own(&self, request: &str, action: &Action) -> Result<(), String> {
        self.own().request(request, action)
    }

    /// Remember an authenticated worker's completed install after reconnecting.
    pub(crate) fn registered_install(&self, host: &str, answer: Answer) {
        if answer.outcome != "installed" {
            return;
        }
        let Some(id) = answer.id.as_deref() else {
            return;
        };
        // A previous order's fallback install answers under a request id,
        // but the deploy waits for the order's id.
        let id = id.strip_suffix("-install").unwrap_or(id).to_string();
        let mut inner = self.lock();
        inner.installs.retain(|(_, at), _| at != host);
        inner.installs.insert((id, host.to_string()), Some(answer));
    }

    /// How the update of `host` stands, since yardd refused its worker.
    pub(crate) fn update_of(&self, host: &str) -> Option<HostUpdate> {
        self.lock().updates.get(host).copied()
    }

    pub(crate) fn note_update(&self, host: &str, update: Option<HostUpdate>) {
        let mut inner = self.lock();
        match update {
            Some(update) => inner.updates.insert(host.to_string(), update),
            None => inner.updates.remove(host),
        };
    }

    /// Whether this host reported its completed install for this deploy.
    pub(super) fn reported_install(&self, request_prefix: &str, host: &str) -> bool {
        self.lock().installs.iter().any(|((id, at), answer)| {
            at == host
                && id.starts_with(request_prefix)
                && answer
                    .as_ref()
                    .is_some_and(|answer| answer.outcome == "installed")
        })
    }

    #[cfg(test)]
    pub(crate) fn forget_installs(&self) {
        self.lock().installs.clear();
    }

    /// Successful helper warnings for this deploy, keyed by their host.
    pub(super) fn warnings(&self, request_prefix: &str) -> Vec<(String, String)> {
        self.lock()
            .installs
            .iter()
            .filter_map(|((id, host), answer)| {
                let answer = answer.as_ref()?;
                let reason = answer
                    .reason
                    .as_deref()
                    .filter(|reason| !reason.is_empty())?;
                (id.starts_with(request_prefix) && answer.outcome == "installed")
                    .then(|| (host.clone(), reason.to_string()))
            })
            .collect()
    }

    /// The last answer of yardd's own host's helper.
    pub(crate) fn own_answer(&self) -> Result<Answer, String> {
        self.own().answer()
    }

    /// The build yardd's own host's helper keeps from before the running one.
    pub(crate) fn build_before(&self) -> Result<Option<BuildBefore>, String> {
        self.own().build_before()
    }

    /// Have `host`'s worker carry out `order`, and wait for its helper's
    /// last answer: minutes, for a download. An install restarts the worker
    /// and so ends as [`PortError::HostDown`]; the same order asked again,
    /// once the worker is back, gives the answer and does nothing twice.
    pub(crate) fn ask_host(
        &self,
        workers: &Workers,
        host: &str,
        order: &UpdateOrder,
    ) -> Result<Answer, PortError> {
        let down = || PortError::HostDown {
            host: host.to_string(),
        };
        let connection = workers.get(host).ok_or_else(down)?;
        let order = order.clone();
        let wrong = |message: String| PortError::Failed {
            port: "update helper",
            message,
        };
        match connection.call(|id| Message::Update { id, order })? {
            Message::Reply { ok, .. } => {
                serde_json::from_value(ok).map_err(|error| wrong(error.to_string()))
            }
            other => Err(wrong(format!("expected a reply: {other:?}"))),
        }
    }

    /// Have a thread ask the helper of the lane host `host` how the running
    /// deploy's install ended there, unless one does or it is known. It may
    /// wait minutes, since the helper first watches the services it started.
    /// One that got no answer is asked again by the next call.
    pub(super) fn ask_install(
        shared: &Arc<Shared>,
        config: &Config,
        store: &Store,
        host: &str,
    ) -> Result<(), StoreError> {
        if shared.workers.get(host).is_none() {
            return Ok(());
        }
        let Some((_, order)) = shared.helpers.wanted(config, store, host)? else {
            return Ok(());
        };
        let key = (order.id.clone(), host.to_string());
        {
            let mut inner = shared.helpers.lock();
            // What an earlier deploy's hosts said is of no use now.
            inner.installs.retain(|(id, _), _| *id == order.id);
            if inner.installs.contains_key(&key) {
                return Ok(());
            }
            inner.installs.insert(key.clone(), None);
        }
        let shared = shared.clone();
        std::thread::spawn(move || {
            let _cpu = shared.work.cpu_span("deploy install");
            let (id, host) = &key;
            let asked = shared.helpers.ask_host(&shared.workers, host, &order);
            let mut inner = shared.helpers.lock();
            // A reconnect may already have reported a completed install.
            // An older in-flight request must not overwrite or remove it.
            if !matches!(inner.installs.get(&key), Some(None)) {
                return;
            }
            match asked {
                Ok(last) => {
                    inner.installs.insert(key, Some(last));
                }
                Err(error) => {
                    eprintln!("yardd: {id}: no answer yet from {host}'s update helper: {error}");
                    inner.installs.remove(&key);
                }
            }
        });
        Ok(())
    }

    /// How the install of the order `id` ended on the lane host `host`, once
    /// its helper has said.
    pub(super) fn install_on(&self, id: &str, host: &str) -> Option<Answer> {
        let key = (id.to_string(), host.to_string());
        self.lock().installs.get(&key).cloned().flatten()
    }

    /// The repo the last token was asked for.
    #[cfg(test)]
    pub(crate) fn asked_for(&self) -> Option<String> {
        self.lock().asked_for.clone()
    }

    /// A read-only GitHub token for a helper's fetch from yard's own repo:
    /// `kept`, the one a deploy recorded, else the config's.
    pub(crate) fn token(
        &self,
        config: &Config,
        tokens: &TokenCache,
        kept: Option<&str>,
    ) -> Result<LaneToken, String> {
        let repo = kept.or_else(|| config.own_repo()).ok_or(
            "yardd serves more than one repo, and [service] own_repo in yard.toml names none as \
             yard's",
        )?;
        #[cfg(test)]
        {
            let mut inner = self.lock();
            inner.asked_for = Some(repo.to_string());
            if let Some(token) = &inner.token {
                return Ok(LaneToken(token.clone()));
            }
        }
        let served = config
            .repos
            .get(repo)
            .ok_or_else(|| format!("{repo} is not served"))?;
        live_github(config, &served.base_branch, tokens)
            .map_err(|error| error.to_string())?
            .with_actor(YARDD.to_string())
            .scoped_token(
                repo,
                &json!({"contents": "read", "actions": "read", "checks": "read"}),
            )
            .map(|token| LaneToken(token.token))
            .map_err(|error| error.to_string())
    }

    /// The order that brings a lane host to this yardd's build, with no
    /// token yet; `None` when no deploy put yardd on it. While a deploy
    /// runs, each host of it does what yardd's own did, an `install` or a
    /// `previous`, until yardd chose to keep or undo the build. After one
    /// that was rolled back, each puts back the build yardd is on again;
    /// after one that was kept, each host it left out gets its build. Never
    /// one for yardd's own host: its binaries come from the helper there.
    /// With the order comes the repo the deploy began with: while it runs,
    /// and after it only when the config names none.
    fn wanted(
        &self,
        config: &Config,
        store: &Store,
        host: &str,
    ) -> Result<Option<(Option<String>, UpdateOrder)>, StoreError> {
        if host == config.service.host {
            return Ok(None);
        }
        let (own, build) = {
            let inner = self.lock();
            (inner.own.clone(), inner.build.clone())
        };
        let Some(build) = build else { return Ok(None) };
        let order = |id: String, action, commit: String, review_left_out: bool| {
            commit.starts_with(&build).then_some(UpdateOrder {
                id,
                action,
                commit,
                token: None,
                review_left_out,
            })
        };
        if let Some(deploy) = store.deploy()? {
            let left_out = deploy.without.iter().any(|left| left == host);
            if deploy.step < DeployStep::Yardd || deploy.ending.is_some() || left_out {
                return Ok(None);
            }
            let prefix = format!("{}-", deploy.name());
            let action = own
                .answer()
                .ok()
                .filter(|last| last.id.as_deref().is_some_and(|id| id.starts_with(&prefix)))
                .and_then(|last| match last.action.as_deref() {
                    Some("install") => Some(OrderKind::Install),
                    Some("previous") => Some(OrderKind::Previous),
                    _ => None,
                });
            let id = deploy.request_id();
            let review_left_out = deploy.without.iter().any(|left| left == REVIEW_WORKER);
            let order = action.and_then(|action| order(id, action, deploy.commit, review_left_out));
            return Ok(order.map(|order| (deploy.own_repo, order)));
        }
        let Some((deploy, outcome)) = store.deploy_that_changed_builds()? else {
            return Ok(None);
        };
        let kept = deploy
            .own_repo
            .clone()
            .filter(|_| config.own_repo().is_none());
        // An id no request of the deploy had.
        let id = format!("{}-{}", deploy.name(), deploy.request + 1);
        let review_left_out = deploy.without.iter().any(|left| left == REVIEW_WORKER);
        if outcome == "done" {
            // A `previous` falls back to a fetch and an install.
            let left_out = deploy.without.iter().any(|left| left == host);
            return Ok(left_out
                .then(|| order(id, OrderKind::Previous, deploy.commit, review_left_out))
                .flatten()
                .map(|order| (kept, order)));
        }
        Ok(own
            .answer()
            .ok()
            .and_then(|last| last.running)
            .and_then(|running| order(id, OrderKind::Previous, running, review_left_out))
            .map(|order| (kept, order)))
    }

    /// yardd refuses the worker of the lane host `host` for its build, and
    /// its token is proven: the order to send with the refusal, and what the
    /// refusal says besides. `last` is the answer of its helper that the
    /// worker reports. When that ended this very order, none is sent: the
    /// host stays out, and the chief, or the owner with none, is told once.
    pub(crate) fn refusing(
        &self,
        config: &Config,
        store: &Store,
        tokens: &TokenCache,
        host: &str,
        last: Option<&Answer>,
    ) -> (Option<UpdateOrder>, Option<String>) {
        let (kept, mut order) = match self.wanted(config, store, host) {
            Ok(Some(wanted)) => wanted,
            Ok(None) => {
                // The hosts of a deploy, and those it left out, are given
                // their order later.
                let update = match store.deploy() {
                    Ok(None) => HostUpdate::Failed,
                    _ => HostUpdate::Going,
                };
                self.note_update(host, Some(update));
                return (None, None);
            }
            Err(error) => {
                eprintln!("yardd: no build is named to {host}: {error}");
                return (None, None);
            }
        };
        let (why, again) = match standing(&order, last) {
            Standing::Open => (None, true),
            Standing::Unanswered(why) => (Some(why), true),
            Standing::Ended(why) => (Some(why), false),
        };
        let update = match again {
            true => HostUpdate::Going,
            false => HostUpdate::Failed,
        };
        self.note_update(host, Some(update));
        if let (Some(why), Some(last)) = (&why, last) {
            tell(config, store, host, &order, (&last.outcome, why), again);
        }
        // An install's build was fetched before the deploy began.
        if again && order.action != OrderKind::Install {
            match self.token(config, tokens, kept.as_deref()) {
                Ok(token) => order.token = Some(token),
                Err(error) => eprintln!("yardd: no token for {host} to fetch a build: {error}"),
            }
        }
        let says = why.map(|why| format!("its update helper did not install yardd's build: {why}"));
        (again.then_some(order), says)
    }
}

/// Tell the chief, or the owner with none, that `order` ended on `host` with
/// `outcome` and why; the store keeps it to once.
fn tell(
    config: &Config,
    store: &Store,
    host: &str,
    order: &UpdateOrder,
    (outcome, why): (&str, &str),
    again: bool,
) {
    let next = match again {
        true => "yardd asks again each time its worker connects.",
        false => "yardd does not ask again.",
    };
    let body = format!(
        "{host} takes no jobs: it is not on yardd's build\n\n\
         Its update helper's reason: {why}\n\n{next}\n\n\
         yardd asked it for build {} ({}).",
        order.commit, order.id
    );
    let to = config.chief().unwrap_or(OWNER);
    if let Err(error) = store.alert_host_left_out(to, (&order.id, host, outcome), body) {
        eprintln!("yardd: the chief is not told of {host}: {error}");
    }
}

#[cfg(test)]
mod tests;
