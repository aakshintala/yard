//! A ticket that is to move off its host starts no further job there
//! (`docs/design/parks.md`, section 3).

use crate::hermetic;

use std::cell::Cell;
use std::sync::Arc;
use std::time::Duration;

use yard::conductor::{Conductor, OtherHosts, Outcome, Wait};
use yard::ports::PortError;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::Git;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::job_runner::JobRunner;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::store::{NewTicket, Store, StoreError, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

const REPO: &str = "example/widgets";

/// Says the ticket is to move from its `from`th ask on.
struct Yielding {
    from: u32,
    asked: Cell<u32>,
}

impl Yielding {
    fn from(from: u32) -> Yielding {
        Yielding {
            from,
            asked: Cell::new(0),
        }
    }
}

impl OtherHosts for Yielding {
    fn on_host(
        &self,
        _host: &str,
        _check: &str,
        _run: &mut dyn FnMut(&dyn Git, &dyn JobRunner),
    ) -> Result<(), PortError> {
        unreachable!("the ticket has no host check")
    }

    fn yields(&self, _ticket: TicketId) -> Result<bool, StoreError> {
        self.asked.set(self.asked.get() + 1);
        Ok(self.asked.get() >= self.from)
    }
}

#[test]
fn a_yielding_ticket_starts_no_job() {
    starts_no_job(1);
}

/// The note lands after the pass first asked, while it made up the job.
#[test]
fn a_ticket_noted_while_its_job_is_made_up_starts_none() {
    starts_no_job(2);
}

fn starts_no_job(from: u32) {
    let yielding = Yielding::from(from);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let passes = hermetic::temp_path(&format!("yielding-{from}"));
    let _ = std::fs::remove_dir_all(&passes);
    let store = Store::in_memory(clock).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let (github, git, jobs) = (FakeCodeHost::new(), FakeGit::new(), FakeJobRunner::new());
    let conductor = Conductor {
        fresh: None,
        hosts: None,
        others: Some(&yielding),
        store: &store,
        code_host: &github,
        jobs: &jobs,
        git: &git,
        holder: "lane-a".to_string(),
        host: "test-host".to_string(),
        passes: passes.clone(),
        repo: REPO.to_string(),
        config: Arc::new(yard::conductor::settings::testing::config_leased(
            REPO,
            Duration::from_secs(600),
        )),
        retake: None,
        told_main_red: Default::default(),
    };
    let outcome = conductor.run(ticket).unwrap().outcome;
    let _ = std::fs::remove_dir_all(&passes);

    assert!(
        matches!(
            outcome,
            Outcome::Wait {
                on: Wait::Moving,
                ..
            }
        ),
        "{outcome:?}"
    );
    assert!(store.jobs(ticket).unwrap().is_empty());
}
