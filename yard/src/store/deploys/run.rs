//! The moves yardd's own run of a deploy records before it makes them
//! (docs/design/worker.md, section 9a): into the drain, on to the next step,
//! the choice to keep or undo the new build, and a stop. Each is one
//! transaction and is made only from the state it belongs to, so a restarted
//! yardd that makes it again changes nothing.

use rusqlite::params;

use super::{Deploy, DeployStep};
use crate::store::{Caps, REVIEW_WORKER, Store, StoreError};

/// What yardd chose to do with the new build once its own host answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Every host is back on it.
    Keep,
    /// A host was not back in time: every host goes back to its old build.
    Undo,
}

impl Ending {
    /// The choice's name in the store.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Ending::Keep => "keep",
            Ending::Undo => "undo",
        }
    }

    pub(super) fn parse(name: &str) -> Option<Ending> {
        [Ending::Keep, Ending::Undo]
            .into_iter()
            .find(|ending| ending.as_str() == name)
    }
}

/// What a `yard deploy stop` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// It ended the deploy, and the caps from before the drain are back.
    Stopped(Deploy),
    /// No deploy runs.
    NoneRuns,
    /// The hosts are changing build, so the deploy ends by itself.
    Changing(Deploy),
    /// The new build is kept already.
    Kept(Deploy),
}

impl Store {
    /// Move running deploy `id` from the fetch into its drain: keep the caps
    /// `hosts` have now, then set each one's jobs and build slots to 0. Each
    /// host comes with the config's caps, whose lanes hold where `yard caps`
    /// set none, since the drain leaves the lanes. A review worker the deploy
    /// began with stays in its caps: it has none of its own to drain. `false`,
    /// and nothing changed, when it is not in its fetch.
    pub(crate) fn begin_drain(
        &self,
        id: i64,
        hosts: &[(String, Caps)],
    ) -> Result<bool, StoreError> {
        self.atomically(|| {
            let mut names: Vec<String> = hosts.iter().map(|(host, _)| host.clone()).collect();
            if self
                .deploy()?
                .is_some_and(|deploy| deploy.caps.contains_key(REVIEW_WORKER))
            {
                names.push(REVIEW_WORKER.to_string());
            }
            let caps = serde_json::to_string(&self.caps_now(&names)?)?;
            let now = self.now().0;
            let moved = self.conn.execute(
                "UPDATE deploys SET step = 'drain', step_at = ?2, drained_at = ?2, caps = ?3
                 WHERE id = ?1 AND ended_at IS NULL AND step = 'fetch'",
                params![id, now, caps],
            )? == 1;
            if !moved {
                return Ok(false);
            }
            for (host, config) in hosts {
                let lanes = self.caps(host)?.unwrap_or(*config).lanes;
                self.set_caps(host, Caps { lanes, builds: 0 })?;
                self.set_job_cap(host, 0)?;
            }
            Ok(true)
        })
    }

    /// Move running deploy `id` from step `from` to `to`. Into the yardd step
    /// it also takes the id of the install request, so no restart can ask for
    /// it under a second id. `false`, and nothing changed, when it is not in
    /// `from`.
    pub(crate) fn next_deploy_step(
        &self,
        id: i64,
        from: DeployStep,
        to: DeployStep,
    ) -> Result<bool, StoreError> {
        let asked = i64::from(to == DeployStep::Yardd);
        Ok(self.conn.execute(
            "UPDATE deploys SET step = ?3, step_at = ?4, request = request + ?5
             WHERE id = ?1 AND ended_at IS NULL AND step = ?2",
            params![id, from.as_str(), to.as_str(), self.now().0, asked],
        )? == 1)
    }

    /// Record that deploy `id`'s new build is to be kept or undone, and take
    /// the id of that request. `false`, and nothing changed, when it is not
    /// unconfirmed in its workers step, or a choice is recorded already.
    pub(crate) fn choose_ending(&self, id: i64, ending: Ending) -> Result<bool, StoreError> {
        Ok(self.conn.execute(
            "UPDATE deploys SET ending = ?2, request = request + 1
             WHERE id = ?1 AND ended_at IS NULL AND confirmed_at IS NULL
               AND step = 'workers' AND ending IS NULL",
            params![id, ending.as_str()],
        )? == 1)
    }

    /// Turn a chosen keep, which the helper has not acted on, into an undo.
    pub(crate) fn undo_instead_of_keep(&self, id: i64) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE deploys SET ending = ?2, request = request + 1
             WHERE id = ?1 AND ended_at IS NULL AND confirmed_at IS NULL
               AND step = 'workers' AND ending = ?3",
            params![id, Ending::Undo.as_str(), Ending::Keep.as_str()],
        )?;
        Ok(())
    }

    /// Stop the deploy that runs, in the caller's transaction if there is
    /// one: before any host changes build, or once the chief was told that
    /// the new build is still not confirmed, which nothing else would end.
    pub(crate) fn stop_deploy(&self) -> Result<Stop, StoreError> {
        self.joined(|| {
            let Some(deploy) = self.deploy()? else {
                return Ok(Stop::NoneRuns);
            };
            if deploy.confirmed_at.is_some() || deploy.step == DeployStep::Caps {
                return Ok(Stop::Kept(deploy));
            }
            if deploy.step >= DeployStep::Yardd && deploy.told_at.is_none() {
                return Ok(Stop::Changing(deploy));
            }
            self.end_deploy(deploy.id, "stopped")?;
            Ok(Stop::Stopped(deploy))
        })
    }

    /// The newest deploy, running or ended, with its outcome.
    pub(crate) fn newest_deploy(&self) -> Result<Option<(Deploy, Option<String>)>, StoreError> {
        self.last_deploy("TRUE")
    }

    /// The newest ended deploy that changed the hosts' build, with its
    /// outcome: `done` or `rolled back`. One that failed or was stopped
    /// before that says nothing about the build they should run.
    pub(crate) fn deploy_that_changed_builds(
        &self,
    ) -> Result<Option<(Deploy, String)>, StoreError> {
        let last = self.last_deploy("outcome IN ('done', 'rolled back')")?;
        Ok(last.and_then(|(deploy, outcome)| Some((deploy, outcome?))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    const CONFIG: Caps = Caps {
        lanes: 3,
        builds: 5,
    };

    #[test]
    fn the_drain_keeps_the_caps_set_during_the_fetch_and_is_begun_once() {
        let (store, clock) = store();
        let deploy = store
            .begin_deploy_without("abc", &["box".into()], &["mac".into()], None)
            .unwrap()
            .unwrap();
        assert_eq!(deploy.without, ["mac"]);
        assert_eq!((deploy.step_at, deploy.drained_at), (None, None));
        store.set_job_cap("box", 7).unwrap();
        clock.advance(std::time::Duration::from_secs(5));
        let hosts = [("box".to_string(), CONFIG), ("mac".to_string(), CONFIG)];
        assert!(store.begin_drain(deploy.id, &hosts).unwrap());
        for host in ["box", "mac"] {
            let drained = Caps {
                lanes: 3,
                builds: 0,
            };
            assert_eq!(store.caps(host).unwrap(), Some(drained));
            assert_eq!(store.job_cap(host).unwrap(), Some(0));
        }
        // A second start of the step must not take the 0s for the old caps.
        assert!(!store.begin_drain(deploy.id, &hosts).unwrap());
        let now = store.deploy().unwrap().unwrap();
        assert_eq!(now.step, DeployStep::Drain);
        assert_eq!(now.step_at, now.drained_at);
        assert!(now.drained_at.unwrap() > now.started_at);
        assert!(matches!(store.stop_deploy().unwrap(), Stop::Stopped(_)));
        assert_eq!(store.job_cap("box").unwrap(), Some(7));
        assert_eq!(store.job_cap("mac").unwrap(), None);
        assert_eq!(store.caps("box").unwrap(), None);
        assert_eq!(store.stop_deploy().unwrap(), Stop::NoneRuns);
        assert_eq!(store.deploy_that_changed_builds().unwrap(), None);
    }

    #[test]
    fn each_move_is_made_once_and_takes_its_request_id_with_it() {
        let (store, _) = store();
        let id = store.begin_deploy("abc", &[]).unwrap().unwrap().id;
        let request = || store.deploy().unwrap().unwrap().request;
        store.deploy_request(id).unwrap();
        assert!(!store.choose_ending(id, Ending::Keep).unwrap());
        assert!(store.begin_drain(id, &[]).unwrap());
        let (drain, yardd) = (DeployStep::Drain, DeployStep::Yardd);
        assert!(store.next_deploy_step(id, drain, yardd).unwrap());
        assert!(!store.next_deploy_step(id, drain, yardd).unwrap());
        assert_eq!(request(), 2);
        assert!(matches!(store.stop_deploy().unwrap(), Stop::Changing(_)));
        store
            .next_deploy_step(id, yardd, DeployStep::Workers)
            .unwrap();
        assert_eq!(request(), 2);
        assert!(store.choose_ending(id, Ending::Undo).unwrap());
        assert!(!store.choose_ending(id, Ending::Keep).unwrap());
        let deploy = store.deploy().unwrap().unwrap();
        assert_eq!((deploy.ending, deploy.request), (Some(Ending::Undo), 3));

        // Nothing but a stop ends one the chief was told is stuck.
        assert!(store.tell_deploy(id).unwrap());
        assert!(matches!(store.stop_deploy().unwrap(), Stop::Stopped(_)));
        assert_eq!(store.unconfirmed_deploy().unwrap(), None);

        let next = store.begin_deploy("def", &[]).unwrap().unwrap().id;
        store.deploy_step(next, DeployStep::Workers).unwrap();
        store.confirm_deploy(next).unwrap();
        assert!(matches!(store.stop_deploy().unwrap(), Stop::Kept(_)));
        store.end_deploy(next, "done").unwrap();
        let (last, outcome) = store.deploy_that_changed_builds().unwrap().unwrap();
        assert_eq!((last.id, outcome.as_str()), (next, "done"));
    }
}
