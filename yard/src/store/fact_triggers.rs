//! Commitment triggers on what `yardd` itself knows, so a role waits on the
//! fact and does not poll the clock with `at:` (`docs/design/roles.md`,
//! section 2a): `live:<ticket>` and `deploy:done` at the start of a `yardd`
//! run, `job:<id>:ended` and `ticket:<id>:job_ended` in the store call that
//! ends a job, `host:<name>:free` on the dispatcher's tick. Each fires once.
//!
//! Holds: the add-time checks of these triggers, the firing of each, and
//! whether a ticket is merged or live in the running build.
//!
//! Edit it for: these triggers (`docs/design/roles.md`, section 2a).

use rusqlite::{OptionalExtension, params};

use super::commitments::{COLUMNS, row_commitment, text_of};
use super::{Commitment, CommitmentState, Store, StoreError, TicketState, Trigger};
use crate::types::{JobId, TicketId};

impl Store {
    /// Refuse a trigger of this module's that could never fire or has
    /// already happened: `live:` on a ticket closed unmerged or already live
    /// in the running build, and `job:<id>:ended` on a missing or ended job.
    pub(super) fn check_fact_trigger(&self, trigger: &Trigger) -> Result<(), StoreError> {
        match trigger {
            Trigger::Live(id) => {
                let ticket = self.ticket(*id)?;
                if ticket.state == TicketState::Closed && !self.merged(*id)? {
                    return Err(StoreError::Board(format!(
                        "live:{id} is refused: {id} closed unmerged and will never be live"
                    )));
                }
                if self.live(*id)? {
                    return Err(StoreError::Board(format!(
                        "live:{id} is refused: {id} is live in the running build already, \
                         act on it now"
                    )));
                }
            }
            Trigger::JobEnded(job) => {
                let ended: Option<Option<i64>> = self
                    .conn
                    .query_row("SELECT ended_at FROM jobs WHERE id = ?1", [job], |row| {
                        row.get(0)
                    })
                    .optional()?;
                match ended {
                    None => {
                        return Err(StoreError::Board(format!(
                            "job:{job}:ended is refused: there is no job {job}"
                        )));
                    }
                    Some(Some(_)) => {
                        return Err(StoreError::Board(format!(
                            "job:{job}:ended is refused: job {job} has ended already"
                        )));
                    }
                    Some(None) => {}
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// Whether the ticket has a `merge.done`.
    pub(super) fn merged(&self, ticket: TicketId) -> Result<bool, StoreError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM events WHERE ticket_id = ?1 AND name = 'merge.done')",
            [ticket.0],
            |row| row.get(0),
        )?)
    }

    /// Whether the ticket's merge commit is in the running build: the
    /// newest run's version names a commit (`<version>+<hex>`), that commit
    /// is the merge commit of a `merge.done` on a ticket of the same repo,
    /// and the ticket's own `merge.done` is no later. Main is linear (pull
    /// requests are squash merged), so an earlier merge is in a later
    /// build. A build of a commit no `merge.done` names, as a hand push,
    /// makes no ticket live.
    pub(super) fn live(&self, ticket: TicketId) -> Result<bool, StoreError> {
        let Some(build) = self.running_build()? else {
            return Ok(false);
        };
        Ok(self.conn.query_row(
            "SELECT EXISTS (
                 SELECT 1 FROM events e JOIN tickets t ON t.id = e.ticket_id
                 WHERE e.ticket_id = ?1 AND e.name = 'merge.done'
                   AND e.seq <= (
                       SELECT MAX(b.seq) FROM events b JOIN tickets bt ON bt.id = b.ticket_id
                       WHERE b.name = 'merge.done' AND bt.repo = t.repo
                         AND lower(substr(json_extract(b.payload, '$.commit'), 1, ?3)) = ?2))",
            params![ticket.0, build, build.len() as i64],
            |row| row.get(0),
        )?)
    }

    /// The commit the newest `yardd` run was built from, as its version
    /// names it after `+`, in lower case; `None` when it names none.
    fn running_build(&self) -> Result<Option<String>, StoreError> {
        let version: Option<Option<String>> = self
            .conn
            .query_row(
                "SELECT version FROM yardd_runs ORDER BY id DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        Ok(version
            .flatten()
            .and_then(|version| Some(version.split_once('+')?.1.to_ascii_lowercase()))
            .filter(|hex| hex.len() >= 7 && hex.bytes().all(|b| b.is_ascii_hexdigit())))
    }

    /// Fire, at the start of a `yardd` run, `deploy:done` when the last run
    /// ran another version (`last` is its version, `Some(None)` a run from
    /// before versions were recorded, `None` no run), and every `live:`
    /// whose ticket the new run's build carries. For the caller's
    /// transaction: [`Store::start_yardd_run_of`] calls it after the insert.
    pub(super) fn fire_on_yardd_run(
        &self,
        last: Option<Option<String>>,
        version: &str,
    ) -> Result<(), StoreError> {
        if let Some(last) = last
            && last.as_deref() != Some(version)
        {
            let matched = format!(
                "deploy: {} -> {version}",
                last.as_deref().unwrap_or("unknown")
            );
            for commitment in self.open_one_shot("deploy:%")? {
                if Trigger::parse(&commitment.trigger).ok() == Some(Trigger::DeployDone) {
                    self.fire(&commitment, &matched, None)?;
                }
            }
        }
        let build = self.running_build()?;
        for commitment in self.open_one_shot("live:%")? {
            if let Ok(Trigger::Live(ticket)) = Trigger::parse(&commitment.trigger)
                && self.live(ticket)?
            {
                let matched = format!("build: {}", build.as_deref().unwrap_or("unknown"));
                self.fire(&commitment, &matched, None)?;
            }
        }
        Ok(())
    }

    /// Fire `job:<id>:ended` for the job and `ticket:<id>:job_ended` for its
    /// ticket. For the caller's transaction: [`Store::finish_job_using`]
    /// calls it after the job's end is written.
    pub(super) fn fire_on_job_end(&self, job: JobId) -> Result<(), StoreError> {
        let ticket: Option<i64> = self
            .conn
            .query_row(
                "SELECT runs.ticket_id FROM jobs JOIN runs ON runs.id = jobs.run_id
                 WHERE jobs.id = ?1",
                [job.0],
                |row| row.get(0),
            )
            .optional()?;
        let ticket = ticket.map(TicketId);
        let matched = format!("job: {} ended", job.0);
        for commitment in self.open_one_shot("job:%")? {
            if Trigger::parse(&commitment.trigger).ok() == Some(Trigger::JobEnded(job.0)) {
                self.fire(&commitment, &matched, ticket)?;
            }
        }
        if let Some(ticket) = ticket {
            for commitment in self.open_one_shot("ticket:%:job_ended")? {
                if Trigger::parse(&commitment.trigger).ok() == Some(Trigger::TicketJobEnded(ticket))
                {
                    self.fire(&commitment, &matched, None)?;
                }
            }
        }
        Ok(())
    }

    /// Fire every `host:<host>:free`, in one transaction. The dispatcher
    /// calls it on each tick that finds a lane or build slot free on the
    /// connected `host`; a tick with none waiting writes nothing.
    pub fn fire_host_free(&self, host: &str) -> Result<(), StoreError> {
        let waiting: Vec<Commitment> = self
            .open_one_shot("host:%")?
            .into_iter()
            .filter(|commitment| {
                Trigger::parse(&commitment.trigger).ok()
                    == Some(Trigger::HostFree(host.to_string()))
            })
            .collect();
        if waiting.is_empty() {
            return Ok(());
        }
        self.joined(|| {
            for commitment in &waiting {
                self.fire(commitment, &format!("host: {host} free"), None)?;
            }
            Ok(())
        })
    }

    /// The open one-shot commitments whose trigger is `LIKE` `pattern`.
    fn open_one_shot(&self, pattern: &str) -> Result<Vec<Commitment>, StoreError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {COLUMNS} FROM commitments
             WHERE repeat = 0 AND state = ?1 AND trigger LIKE ?2 ORDER BY id"
        ))?;
        let rows = statement.query_map(
            params![text_of(CommitmentState::Open)?, pattern],
            row_commitment,
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::ports::job_runner::{JobKind, JobState};
    use crate::store::testing::{new_ticket, store, ticket};
    use crate::store::{Post, PostFilter, PostKind};

    const CAP: u32 = 30;

    fn due(store: &Store, role: &str) -> Vec<Post> {
        store
            .read_posts(&PostFilter {
                addressee: role,
                after: 0,
                kind: Some(PostKind::Due),
                open_questions: false,
            })
            .unwrap()
    }

    fn state(store: &Store, commitment: &Commitment) -> CommitmentState {
        store.commitment(commitment.id).unwrap().state
    }

    fn merge(store: &Store, ticket: TicketId, commit: &str) {
        store
            .append_event(ticket, "merge.done", &json!({"pr": 1, "commit": commit}))
            .unwrap();
    }

    fn job(store: &Store, ticket: TicketId) -> JobId {
        let run = store.start_run(ticket, "a").unwrap();
        store.new_job(run, ticket, JobKind::Build).unwrap().id
    }

    #[test]
    fn the_fact_triggers_parse_and_their_other_forms_are_refused() {
        let t4 = TicketId(4);
        for (written, parsed) in [
            ("live:t-4", Trigger::Live(t4)),
            ("live:4", Trigger::Live(t4)),
            ("job:24909:ended", Trigger::JobEnded(24909)),
            ("ticket:t-4:job_ended", Trigger::TicketJobEnded(t4)),
            ("host:box:free", Trigger::HostFree("box".to_string())),
            ("deploy:done", Trigger::DeployDone),
        ] {
            assert_eq!(Trigger::parse(written).unwrap(), parsed, "{written}");
        }
        for bad in [
            "live",
            "live:x",
            "live:t-4:x",
            "job:x:ended",
            "job:0:ended",
            "job:5",
            "job:5:ended:x",
            "ticket:t-4:job_ended:x",
            "host::free",
            "host:box",
            "host:box:free:x",
            "deploy",
            "deploy:x",
            "deploy:done:x",
        ] {
            assert!(Trigger::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn deploy_done_fires_once_on_a_run_of_a_new_version() {
        let (store, _) = store();
        store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
        let added = store
            .add_commitment("coordinator", "deploy:done", "check the release", CAP)
            .unwrap();
        // A restart onto the same version is no deploy.
        store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
        assert!(due(&store, "coordinator").is_empty());
        assert_eq!(state(&store, &added), CommitmentState::Open);

        store.start_yardd_run_of("1.0.0+bbbbbbbbbbbb").unwrap();
        store.start_yardd_run_of("1.0.0+cccccccccccc").unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0]
                .body
                .ends_with("deploy: 1.0.0+aaaaaaaaaaaa -> 1.0.0+bbbbbbbbbbbb"),
            "{}",
            posts[0].body
        );
        assert_eq!(state(&store, &added), CommitmentState::Fired);
    }

    #[test]
    fn live_fires_once_on_the_first_run_whose_build_carries_the_merge() {
        let (store, _) = store();
        let early = ticket(&store, "early", &[]).id;
        let waited = ticket(&store, "waited", &[]).id;
        let later = ticket(&store, "later", &[]).id;
        let mut elsewhere = new_ticket("elsewhere", &[]);
        elsewhere.repo = "example/other".to_string();
        let elsewhere = store.new_ticket(&elsewhere).unwrap().id;
        merge(&store, early, "aaaaaaaaaaaa1111");
        store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
        let added = store
            .add_commitment(
                "coordinator",
                &format!("live:{waited}"),
                "tell the owner",
                CAP,
            )
            .unwrap();
        // Merged, but the running build is from before its merge.
        merge(&store, waited, "bbbbbbbbbbbb2222");
        store.start_yardd_run_of("1.0.0+aaaaaaaaaaaa").unwrap();
        // A build of another repo's merge, or of a commit no merge names,
        // carries nothing of this repo's.
        merge(&store, elsewhere, "dddddddddddd4444");
        store.start_yardd_run_of("1.0.0+dddddddddddd").unwrap();
        store.start_yardd_run_of("1.0.0+eeeeeeeeeeee").unwrap();
        assert!(due(&store, "coordinator").is_empty());
        // Closing it after the merge keeps it waiting.
        store.close_ticket(waited).unwrap();
        assert_eq!(state(&store, &added), CommitmentState::Open);

        // A build of a later merge on the same repo carries it.
        merge(&store, later, "cccccccccccc3333");
        store.start_yardd_run_of("1.0.0+CCCCCCCCCCCC").unwrap();
        store.start_yardd_run_of("1.0.0+cccccccccccc").unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].ticket, Some(waited));
        assert!(
            posts[0].body.ends_with("build: cccccccccccc"),
            "{}",
            posts[0].body
        );
        assert_eq!(state(&store, &added), CommitmentState::Fired);

        // Live already: act now. Closed unmerged: never live.
        let error = store
            .add_commitment("coordinator", &format!("live:{early}"), "x", CAP)
            .unwrap_err();
        assert!(
            error.to_string().contains("live in the running build"),
            "{error}"
        );
        let unmerged = ticket(&store, "unmerged", &[]).id;
        store.close_ticket(unmerged).unwrap();
        let error = store
            .add_commitment("coordinator", &format!("live:{unmerged}"), "x", CAP)
            .unwrap_err();
        assert!(error.to_string().contains("never be live"), "{error}");
    }

    #[test]
    fn live_on_a_ticket_that_closes_unmerged_fires_by_the_close_rule() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        store
            .add_commitment("coordinator", &format!("live:{id}"), "x", CAP)
            .unwrap();
        store.close_ticket(id).unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert!(
            posts[0]
                .body
                .ends_with(&format!("ticket closed before live:{id}"))
        );
    }

    #[test]
    fn job_ended_fires_once_on_the_end_of_its_job() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = job(&store, id);
        let waited = job(&store, id);
        let added = store
            .add_commitment(
                "coordinator",
                &format!("job:{}:ended", waited.0),
                "stop it",
                CAP,
            )
            .unwrap();
        store
            .finish_job(other, JobState::Succeeded, "", None)
            .unwrap();
        assert!(due(&store, "coordinator").is_empty());

        store
            .finish_job(waited, JobState::Failed, "", None)
            .unwrap();
        store
            .finish_job(waited, JobState::Failed, "", None)
            .unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].ticket, Some(id));
        assert!(posts[0].body.ends_with(&format!("job: {} ended", waited.0)));
        assert_eq!(state(&store, &added), CommitmentState::Fired);

        // An ended job, or none, would never fire.
        for job in [waited.0, 999] {
            let error = store
                .add_commitment("coordinator", &format!("job:{job}:ended"), "x", CAP)
                .unwrap_err();
            assert!(matches!(error, StoreError::Board(_)), "{error}");
        }
    }

    #[test]
    fn ticket_job_ended_fires_once_on_the_end_of_the_tickets_next_job() {
        let (store, _) = store();
        let id = ticket(&store, "one", &[]).id;
        let other = ticket(&store, "two", &[]).id;
        let added = store
            .add_commitment(
                "coordinator",
                &format!("ticket:{id}:job_ended"),
                "look",
                CAP,
            )
            .unwrap();
        let elsewhere = job(&store, other);
        store
            .finish_job(elsewhere, JobState::Succeeded, "", None)
            .unwrap();
        assert!(due(&store, "coordinator").is_empty());

        let first = job(&store, id);
        let second = job(&store, id);
        store
            .finish_job(first, JobState::Succeeded, "", None)
            .unwrap();
        store
            .finish_job(second, JobState::Succeeded, "", None)
            .unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0].ticket, Some(id));
        assert!(posts[0].body.ends_with(&format!("job: {} ended", first.0)));
        assert_eq!(state(&store, &added), CommitmentState::Fired);
    }

    #[test]
    fn host_free_fires_once_for_its_host() {
        let (store, _) = store();
        let added = store
            .add_commitment("coordinator", "host:box:free", "start t-9 there", CAP)
            .unwrap();
        store.fire_host_free("mac").unwrap();
        assert!(due(&store, "coordinator").is_empty());

        store.fire_host_free("box").unwrap();
        store.fire_host_free("box").unwrap();
        let posts = due(&store, "coordinator");
        assert_eq!(posts.len(), 1);
        assert!(posts[0].body.ends_with("host: box free"));
        assert_eq!(state(&store, &added), CommitmentState::Fired);
    }
}
