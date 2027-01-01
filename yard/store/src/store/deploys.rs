//! The record of a deploy of yard itself (docs/design/worker.md, section 9a):
//! its step, the request yardd last asked its host's updater for, the caps
//! from before the drain, the hosts left out, whether it is a rollback, the
//! store's schema from before it, yard's own repo as it began, whether the new
//! build is confirmed, and whether the chief was told of it and of each host
//! left out.
//! Every place that must not act while it is not confirmed asks
//! [`Store::unconfirmed_deploy`]. The moves yardd's own run of a deploy makes
//! are in `run.rs`.

use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use super::{Caps, NewPost, PostKind, Store, StoreError, YARDD};
use crate::values::ids::Timestamp;

mod run;

pub use run::{Ending, Stop};

/// A step of a deploy, recorded before it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeployStep {
    /// Every host fetches the commit.
    Fetch,
    /// The caps go to 0 and running jobs end.
    Drain,
    /// yardd's own host installs the build.
    Yardd,
    /// Every other host installs it.
    Workers,
    /// The caps from before the drain go back.
    Caps,
}

impl DeployStep {
    /// The step's name in the store and in what a person reads.
    pub fn as_str(self) -> &'static str {
        match self {
            DeployStep::Fetch => "fetch",
            DeployStep::Drain => "drain",
            DeployStep::Yardd => "yardd",
            DeployStep::Workers => "workers",
            DeployStep::Caps => "caps",
        }
    }

    fn parse(name: &str) -> Option<DeployStep> {
        [
            DeployStep::Fetch,
            DeployStep::Drain,
            DeployStep::Yardd,
            DeployStep::Workers,
            DeployStep::Caps,
        ]
        .into_iter()
        .find(|step| step.as_str() == name)
    }
}

/// A host's caps as `yard caps` had set them; `None` is one it had not, so
/// the config's holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostCaps {
    pub lanes: Option<u32>,
    pub builds: Option<u32>,
    pub jobs: Option<u32>,
}

/// One deploy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Deploy {
    pub id: i64,
    pub commit: String,
    pub step: DeployStep,
    /// The counter of the last request asked of the updater, 0 for none.
    pub request: i64,
    /// Each host's caps before the drain.
    pub caps: BTreeMap<String, HostCaps>,
    pub started_at: Timestamp,
    /// When the updater's result file said the build is kept.
    pub confirmed_at: Option<Timestamp>,
    /// The hosts left out: those `--without` named and those asleep.
    pub without: Vec<String>,
    /// Those of `without` left out because their rented machine sleeps.
    pub asleep: Vec<String>,
    /// When the step began; `None` in the first one.
    pub step_at: Option<Timestamp>,
    /// When the drain began.
    pub drained_at: Option<Timestamp>,
    /// What yardd chose to do with the new build, once it chose.
    pub ending: Option<Ending>,
    /// When the chief was told that the build is still not confirmed.
    pub told_at: Option<Timestamp>,
    /// Whether it goes back to the build before.
    pub rollback: bool,
    /// [`Store::schema`] as the deploy began; `None` in a row from before it
    /// was recorded.
    pub schema_before: Option<String>,
    /// Yard's own repo as the deploy began, which it uses to its end; `None`
    /// when none was known.
    pub own_repo: Option<String>,
}

impl Deploy {
    /// The deploy's name, which starts the id of each of its requests.
    pub fn name(&self) -> String {
        name(self.id)
    }

    /// The id of the last request asked of the updater.
    pub fn request_id(&self) -> String {
        format!("{}-{}", self.name(), self.request)
    }

    /// What it is, for a person: a deploy or a rollback, and of which build.
    pub fn what(&self) -> String {
        match self.rollback {
            true => format!("a rollback to {}", self.commit),
            false => format!("a deploy of {}", self.commit),
        }
    }
}

fn name(id: i64) -> String {
    format!("deploy-{id}")
}

/// The id of the deploy that is not confirmed yet, if one is.
pub(super) fn unconfirmed(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    conn.query_row(
        "SELECT id FROM deploys
         WHERE ended_at IS NULL AND confirmed_at IS NULL AND step IN ('yardd', 'workers')",
        [],
        |row| row.get(0),
    )
    .optional()
}

/// [`Store::schema`] of the store, or the copy of one, `conn` has open.
pub(super) fn schema_of(conn: &Connection) -> Result<String, StoreError> {
    let (count, newest): (i64, String) =
        conn.query_row("SELECT count(*), max(name) FROM migrations", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    let squashes = super::baseline::generation(conn)?;
    Ok(format!("{squashes}/{count}/{newest}"))
}

impl Store {
    /// Record a deploy of `commit` at its first step, with the caps `hosts`
    /// have now: `None`, and nothing recorded, while another deploy runs.
    pub fn begin_deploy(
        &self,
        commit: &str,
        hosts: &[String],
    ) -> Result<Option<Deploy>, StoreError> {
        self.begin_deploy_without(commit, hosts, &[], None)
    }

    /// [`Store::begin_deploy`], with the hosts `without` left out of it, and
    /// `own_repo` as yard's own to its end.
    pub fn begin_deploy_without(
        &self,
        commit: &str,
        hosts: &[String],
        without: &[String],
        own_repo: Option<&str>,
    ) -> Result<Option<Deploy>, StoreError> {
        self.begin(commit, hosts, without, own_repo, false)
    }

    /// [`Store::begin_deploy_without`], for a rollback to `commit`, the build
    /// before.
    pub fn begin_rollback(
        &self,
        commit: &str,
        hosts: &[String],
        without: &[String],
        own_repo: Option<&str>,
    ) -> Result<Option<Deploy>, StoreError> {
        self.begin(commit, hosts, without, own_repo, true)
    }

    fn begin(
        &self,
        commit: &str,
        hosts: &[String],
        without: &[String],
        own_repo: Option<&str>,
        rollback: bool,
    ) -> Result<Option<Deploy>, StoreError> {
        self.atomically(|| {
            if self.deploy()?.is_some() {
                return Ok(None);
            }
            self.conn.execute(
                "INSERT INTO deploys (commit_sha, step, caps, without, started_at, rollback, schema_before,
                                      own_repo)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    commit,
                    DeployStep::Fetch.as_str(),
                    serde_json::to_string(&self.caps_now(hosts)?)?,
                    serde_json::to_string(without)?,
                    self.now().0,
                    rollback,
                    self.schema()?,
                    own_repo
                ],
            )?;
            self.deploy()
        })
    }

    /// The store's schema, as text that changes with every migration that
    /// runs, a squash of them too: how many squashes its baseline holds, how
    /// many migrations it records, and the last of them by name.
    pub fn schema(&self) -> Result<String, StoreError> {
        schema_of(&self.conn)
    }

    /// The newest deploy that was kept: the one that put in the build that
    /// runs, unless a build was installed by hand since.
    pub fn last_kept_deploy(&self) -> Result<Option<Deploy>, StoreError> {
        let last = self.last_deploy("outcome = 'done'")?;
        Ok(last.map(|(deploy, _)| deploy))
    }

    /// Each of `hosts`' caps as `yard caps` has set them.
    fn caps_now(&self, hosts: &[String]) -> Result<BTreeMap<String, HostCaps>, StoreError> {
        let mut caps = BTreeMap::new();
        for host in hosts {
            let set = self.caps(host)?;
            caps.insert(
                host.clone(),
                HostCaps {
                    lanes: set.map(|caps| caps.lanes),
                    builds: set.map(|caps| caps.builds),
                    jobs: self.job_cap(host)?,
                },
            );
        }
        Ok(caps)
    }

    /// The deploy that runs now, if one does.
    pub fn deploy(&self) -> Result<Option<Deploy>, StoreError> {
        let last = self.last_deploy("ended_at IS NULL")?;
        Ok(last.map(|(deploy, _)| deploy))
    }

    /// When the last deploy to end ended; `None` before one has.
    pub fn last_deploy_end(&self) -> Result<Option<Timestamp>, StoreError> {
        let at: Option<i64> =
            self.conn
                .query_row("SELECT max(ended_at) FROM deploys", [], |row| row.get(0))?;
        Ok(at.map(Timestamp))
    }

    /// The newest deploy, when it ended with `outcome`; `None` while one
    /// runs.
    #[cfg(any(test, feature = "test-support"))]
    pub fn deploy_ended(&self, outcome: &str) -> Result<Option<Deploy>, StoreError> {
        let last = self.last_deploy("TRUE")?;
        Ok(last
            .filter(|(_, ended)| ended.as_deref() == Some(outcome))
            .map(|(deploy, _)| deploy))
    }

    /// Tell `to` in `body` that `host` is left out for its build, since the
    /// order `request` ended there with `outcome`. `false`, and nothing
    /// posted, when they were told of that before: the record commits with
    /// the post, so once holds over restarts.
    pub fn alert_host_left_out(
        &self,
        to: &str,
        (request, host, outcome): (&str, &str, &str),
        body: String,
    ) -> Result<bool, StoreError> {
        self.joined(|| {
            let new = self.conn.execute(
                "INSERT INTO deploy_hosts_told (request, host, outcome, told_at)
                 VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO NOTHING",
                params![request, host, outcome, self.now().0],
            )? == 1;
            if !new {
                return Ok(false);
            }
            self.alert_naming_hosts(to, body)?;
            Ok(true)
        })
    }

    /// Alert `to` with `body`, from `yardd`.
    pub fn alert_naming_hosts(&self, to: &str, body: String) -> Result<(), StoreError> {
        self.joined(|| {
            self.new_post(&NewPost {
                sender: YARDD.to_string(),
                addressee: Some(to.to_string()),
                kind: PostKind::Alert,
                ticket: None,
                reply_to: None,
                body,
            })?;
            Ok(())
        })
    }

    /// The newest deploy that is `wanted`, with the outcome it ended with.
    fn last_deploy(&self, wanted: &str) -> Result<Option<(Deploy, Option<String>)>, StoreError> {
        Ok(self
            .conn
            .query_row(
                &format!(
                    "SELECT id, commit_sha, step, request, caps, started_at, confirmed_at, outcome,
                            without, step_at, drained_at, ending, told_at, rollback,
                            schema_before, own_repo, asleep
                     FROM deploys WHERE {wanted} ORDER BY id DESC LIMIT 1"
                ),
                [],
                |row| {
                    let text = |index, why: String| {
                        rusqlite::Error::FromSqlConversionFailure(
                            index,
                            rusqlite::types::Type::Text,
                            why.into(),
                        )
                    };
                    let step: String = row.get(2)?;
                    let caps: String = row.get(4)?;
                    let without: String = row.get(8)?;
                    let ending: Option<String> = row.get(11)?;
                    let asleep: String = row.get(16)?;
                    let at = |index| -> rusqlite::Result<Option<Timestamp>> {
                        Ok(row.get::<_, Option<i64>>(index)?.map(Timestamp))
                    };
                    let deploy = Deploy {
                        id: row.get(0)?,
                        commit: row.get(1)?,
                        step: DeployStep::parse(&step)
                            .ok_or_else(|| text(2, format!("no deploy step {step}")))?,
                        request: row.get(3)?,
                        caps: serde_json::from_str(&caps)
                            .map_err(|error| text(4, error.to_string()))?,
                        started_at: Timestamp(row.get(5)?),
                        confirmed_at: at(6)?,
                        without: serde_json::from_str(&without)
                            .map_err(|error| text(8, error.to_string()))?,
                        asleep: serde_json::from_str(&asleep)
                            .map_err(|error| text(16, error.to_string()))?,
                        step_at: at(9)?,
                        drained_at: at(10)?,
                        ending: ending.as_deref().and_then(Ending::parse),
                        told_at: at(12)?,
                        rollback: row.get(13)?,
                        schema_before: row.get(14)?,
                        own_repo: row.get(15)?,
                    };
                    Ok((deploy, row.get(7)?))
                },
            )
            .optional()?)
    }

    /// Leave `hosts` out of running deploy `id`, since their machines sleep:
    /// one it left out already stays as it was. `false`, and nothing recorded,
    /// when it does not run or none is new.
    pub fn leave_out_asleep(&self, id: i64, hosts: &[String]) -> Result<bool, StoreError> {
        self.atomically(|| {
            let Some(mut deploy) = self.deploy()?.filter(|deploy| deploy.id == id) else {
                return Ok(false);
            };
            let mut new = hosts.to_vec();
            new.retain(|host| !deploy.without.contains(host));
            if new.is_empty() {
                return Ok(false);
            }
            deploy.without.extend(new.iter().cloned());
            deploy.asleep.extend(new);
            self.conn.execute(
                "UPDATE deploys SET without = ?2, asleep = ?3 WHERE id = ?1",
                params![
                    id,
                    serde_json::to_string(&deploy.without)?,
                    serde_json::to_string(&deploy.asleep)?
                ],
            )?;
            Ok(true)
        })
    }

    /// Record that running deploy `id` starts `step`. `false`, and nothing
    /// recorded, when it does not run.
    pub fn deploy_step(&self, id: i64, step: DeployStep) -> Result<bool, StoreError> {
        Ok(self.conn.execute(
            "UPDATE deploys SET step = ?2, step_at = ?3 WHERE id = ?1 AND ended_at IS NULL",
            params![id, step.as_str(), self.now().0],
        )? == 1)
    }

    /// Record that running deploy `id` asks its host's updater for one more
    /// thing, before it asks, and give the request's id. `None`, and nothing
    /// recorded, when the deploy does not run.
    pub fn deploy_request(&self, id: i64) -> Result<Option<String>, StoreError> {
        self.atomically(|| {
            self.conn.execute(
                "UPDATE deploys SET request = request + 1 WHERE id = ?1 AND ended_at IS NULL",
                [id],
            )?;
            Ok(self
                .deploy()?
                .filter(|deploy| deploy.id == id)
                .map(|deploy| deploy.request_id()))
        })
    }

    /// The name of the deploy whose new build is not confirmed: until it is,
    /// yardd only answers. It starts no job, activation or pass, writes
    /// nothing to GitHub, and issues, rotates and revokes no token.
    pub fn unconfirmed_deploy(&self) -> Result<Option<String>, StoreError> {
        Ok(unconfirmed(&self.conn)?.map(name))
    }

    /// Record that deploy `id`'s new build is kept, and revoke each token
    /// whose replacement was first used while it was not
    /// ([`Store::token_used`]). `false`, and nothing changed, when `id` is
    /// not the unconfirmed deploy.
    pub fn confirm_deploy(&self, id: i64) -> Result<bool, StoreError> {
        self.atomically(|| {
            if unconfirmed(&self.conn)? != Some(id) {
                return Ok(false);
            }
            self.conn.execute(
                "UPDATE deploys SET confirmed_at = ?2 WHERE id = ?1",
                params![id, self.now().0],
            )?;
            self.finish_rotations()?;
            Ok(true)
        })
    }

    /// Record that the chief is told of unconfirmed deploy `id`, in the
    /// caller's transaction with the post. `false`, and nothing recorded,
    /// when they were told before or `id` is not the unconfirmed deploy.
    pub fn tell_deploy(&self, id: i64) -> Result<bool, StoreError> {
        self.joined(|| {
            if unconfirmed(&self.conn)? != Some(id) {
                return Ok(false);
            }
            Ok(self.conn.execute(
                "UPDATE deploys SET told_at = ?2 WHERE id = ?1 AND told_at IS NULL",
                params![id, self.now().0],
            )? == 1)
        })
    }

    /// Record that running deploy `id` ended with `outcome`. From the drain
    /// on, each host's caps go back to those from before it. An unconfirmed
    /// deploy's end revokes the tokens [`Store::confirm_deploy`] would.
    /// `false`, and nothing changed, when it does not run.
    pub fn end_deploy(&self, id: i64, outcome: &str) -> Result<bool, StoreError> {
        self.joined(|| {
            let Some(deploy) = self.deploy()?.filter(|deploy| deploy.id == id) else {
                return Ok(false);
            };
            if deploy.step >= DeployStep::Drain {
                for (host, caps) in &deploy.caps {
                    self.restore_caps(host, caps)?;
                }
            }
            let held = unconfirmed(&self.conn)?.is_some();
            self.conn.execute(
                "UPDATE deploys SET ended_at = ?2, outcome = ?3 WHERE id = ?1",
                params![id, self.now().0, outcome],
            )?;
            if held {
                self.finish_rotations()?;
            }
            Ok(true)
        })
    }

    /// Put `host`'s caps back to `caps`: one `yard caps` had not set is
    /// cleared, so the config's holds again.
    fn restore_caps(&self, host: &str, caps: &HostCaps) -> Result<(), StoreError> {
        match (caps.lanes, caps.builds) {
            (Some(lanes), Some(builds)) => self.set_caps(host, Caps { lanes, builds })?,
            _ => self.clear_caps(host)?,
        }
        match caps.jobs {
            Some(jobs) => self.set_job_cap(host, jobs),
            None => self.clear_job_cap(host),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing::store;

    #[test]
    fn a_deploy_keeps_its_step_request_and_the_caps_from_before_the_drain() {
        let (store, _) = store();
        assert_eq!(store.deploy().unwrap(), None);
        let before = Caps {
            lanes: 4,
            builds: 2,
        };
        store.set_caps("mac", before).unwrap();
        store.set_job_cap("mac", 9).unwrap();
        let hosts = ["mac".to_string(), "box".to_string()];
        let begun = store.begin_deploy("abc123", &hosts).unwrap().unwrap();
        assert_eq!((begun.step, begun.request), (DeployStep::Fetch, 0));
        assert_eq!(store.begin_deploy("def456", &hosts).unwrap(), None);

        assert!(store.deploy_step(begun.id, DeployStep::Drain).unwrap());
        let drained = Caps {
            lanes: 4,
            builds: 0,
        };
        store.set_caps("mac", drained).unwrap();
        store.set_job_cap("mac", 0).unwrap();
        store.set_caps("box", drained).unwrap();
        store.set_job_cap("box", 0).unwrap();
        let request = store.deploy_request(begun.id).unwrap().unwrap();

        let deploy = store.deploy().unwrap().unwrap();
        assert_eq!(deploy.commit, "abc123");
        assert_eq!(deploy.step, DeployStep::Drain);
        assert_eq!(deploy.request_id(), request);
        assert_eq!(request, format!("deploy-{}-1", begun.id));
        let mac = HostCaps {
            lanes: Some(4),
            builds: Some(2),
            jobs: Some(9),
        };
        assert_eq!(deploy.caps["mac"], mac);
        assert_eq!(deploy.caps["box"], HostCaps::default());

        assert!(store.end_deploy(begun.id, "done").unwrap());
        assert!(!store.end_deploy(begun.id, "done").unwrap());
        assert_eq!(store.deploy().unwrap(), None);
        assert_eq!(store.caps("mac").unwrap(), Some(before));
        assert_eq!(store.job_cap("mac").unwrap(), Some(9));
        assert_eq!(store.caps("box").unwrap(), None, "the config's holds");
        assert_eq!(store.job_cap("box").unwrap(), None);
        assert!(!store.deploy_step(begun.id, DeployStep::Caps).unwrap());
        assert_eq!(store.deploy_request(begun.id).unwrap(), None);
        let next = store.begin_deploy("def456", &hosts).unwrap().unwrap();
        assert!(next.id > begun.id);
        // Before its drain a deploy has changed no caps, so it restores none.
        store.set_job_cap("mac", 3).unwrap();
        store.end_deploy(next.id, "stopped").unwrap();
        assert_eq!(store.job_cap("mac").unwrap(), Some(3));
    }

    #[test]
    fn a_kept_deploy_keeps_the_schema_from_before_it_and_a_rollback_says_so() {
        let (store, _) = store();
        assert_eq!(store.last_kept_deploy().unwrap(), None);
        let schema = store.schema().unwrap();
        let first = store.begin_deploy("abc123", &[]).unwrap().unwrap();
        assert_eq!(first.what(), "a deploy of abc123");
        store.end_deploy(first.id, "done").unwrap();
        let kept = store.last_kept_deploy().unwrap().unwrap();
        assert_eq!((kept.id, kept.rollback), (first.id, false));
        assert_eq!(kept.schema_before.as_ref(), Some(&schema));

        // A migration that sorts before the newest one still changes it.
        store
            .conn
            .execute_batch("INSERT INTO migrations (name, applied_at) VALUES ('0001_late', 0)")
            .unwrap();
        let after = store.schema().unwrap();
        assert_ne!(after, schema);
        crate::store::baseline::set_generation(&store.conn, 99).unwrap();
        assert_ne!(store.schema().unwrap(), after, "a squash");

        let without = ["mac".to_string()];
        let back = store.begin_rollback("def456", &[], &without, None).unwrap();
        let back = back.unwrap();
        assert!(back.rollback);
        assert_eq!(back.without, without);
        assert_eq!(back.what(), "a rollback to def456");
        assert_eq!(
            store.begin_rollback("def456", &[], &[], None).unwrap(),
            None
        );
        store.end_deploy(back.id, "rolled back").unwrap();
        let kept = store.last_kept_deploy().unwrap().unwrap();
        assert_eq!(kept.id, first.id);
    }

    #[test]
    fn a_deploy_is_unconfirmed_from_the_yardd_step_until_confirmed_or_ended() {
        let (store, _) = store();
        assert_eq!(store.unconfirmed_deploy().unwrap(), None);
        let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
        for (step, held) in [
            (DeployStep::Fetch, false),
            (DeployStep::Drain, false),
            (DeployStep::Yardd, true),
            (DeployStep::Workers, true),
        ] {
            store.deploy_step(deploy.id, step).unwrap();
            let name = held.then(|| deploy.name());
            assert_eq!(store.unconfirmed_deploy().unwrap(), name, "{step:?}");
        }
        assert!(!store.confirm_deploy(deploy.id + 1).unwrap());
        assert!(store.confirm_deploy(deploy.id).unwrap());
        assert!(!store.confirm_deploy(deploy.id).unwrap());
        assert_eq!(store.unconfirmed_deploy().unwrap(), None);
        store.end_deploy(deploy.id, "done").unwrap();

        let next = store.begin_deploy("def456", &[]).unwrap().unwrap();
        store.deploy_step(next.id, DeployStep::Yardd).unwrap();
        assert_eq!(store.unconfirmed_deploy().unwrap(), Some(next.name()));
        assert_eq!(store.deploy_ended("done").unwrap(), None, "one runs");
        assert!(!store.tell_deploy(deploy.id).unwrap());
        assert!(store.tell_deploy(next.id).unwrap());
        assert!(!store.tell_deploy(next.id).unwrap(), "once a deploy");
        store.end_deploy(next.id, "rolled back").unwrap();
        let ended = store.deploy_ended("rolled back").unwrap().unwrap();
        assert_eq!(ended.id, next.id);
        assert_eq!(store.deploy_ended("done").unwrap(), None);
        assert_eq!(store.unconfirmed_deploy().unwrap(), None);
    }
}
