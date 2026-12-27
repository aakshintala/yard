//! t-1767: the stall of a ticket that waits on its head's checks, with an
//! open PR and no running job: conductor passes read the checks and the
//! dispatcher's watch judges the ticket, over one store.

use std::sync::Arc;

use yard::dispatcher::Dispatcher;
use yard::service::{Lanes, Shared};

use super::*;

/// The watch alone is under test: the tick's own passes do nothing.
struct NoPasses;
impl Lanes for NoPasses {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, yard::conductor::ConductorError> {
        Err(yard::conductor::ConductorError::Missing("no passes"))
    }
    fn main_ci(
        &self,
        _: &str,
    ) -> Result<yard::ports::github::BaseCi, yard::conductor::ConductorError> {
        Ok(yard::ports::github::BaseCi::Green)
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<yard::store::EventRow>, yard::conductor::ConductorError> {
        unreachable!("no adoption here")
    }
}

/// A ticket whose PR is open with one check pending and queued, at minute 0.
pub(super) struct Waiting {
    pub(super) world: World,
    pub(super) ticket: TicketId,
    config: yard::config::Config,
    dir: std::path::PathBuf,
    minute: u64,
}

impl Waiting {
    pub(super) fn new() -> Waiting {
        let dir = hermetic::temp_path("stallci");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("yard.toml");
        let text = include_str!("../../yard.example.toml")
            .replace("worker_token = \"keys/lane-host.token\"\n", "")
            .replace("worker_listen = \"100.64.0.1:7879\"\n", "");
        std::fs::write(&path, text).unwrap();
        let config = yard::config::Config::load(&path).unwrap();
        let mut world = World::new();
        // The conductor and the watch read one store.
        world.store = yard::store::Store::open(&config.database, world.clock.clone())
            .unwrap()
            .with_routing(config.park_routing());
        let ticket = world.ticket(TicketKind::Task, &[]);
        world.code_host.open_with(CheckState::Pending);
        world.run(ticket);
        Waiting {
            world,
            ticket,
            config,
            dir,
            minute: 0,
        }
    }

    /// The head's checks become these, each a name, a state and whether it
    /// is pending without having started.
    pub(super) fn checks(&self, checks: &[(&str, CheckState, bool)]) {
        let mut snapshot = FakeCodeHost::snapshot_at(&sha("c1"), CheckState::Pending, 1);
        let one = snapshot.checks.remove(0);
        snapshot.checks = checks
            .iter()
            .map(|&(name, state, queued)| {
                let mut check = one.clone();
                check.name = name.to_string();
                check.state = state;
                check.queued = queued;
                check.conclusion = state.conclusion();
                check
            })
            .collect();
        self.world.code_host.set_pr(PrNumber(1), snapshot).unwrap();
    }

    pub(super) fn at(&mut self, minute: u64) {
        let secs = (minute - self.minute) * 60;
        self.world.clock.advance(Duration::from_secs(secs));
        self.minute = minute;
    }

    pub(super) fn pass(&self) {
        self.world.run(self.ticket);
    }

    /// The conditions open after one tick of a dispatcher started now.
    pub(super) fn watch(&self) -> Vec<String> {
        let mut dispatcher = Dispatcher::new(
            self.config.clone(),
            self.world.clock.clone(),
            Arc::new(NoPasses),
            Arc::new(Shared::new(1)),
        )
        .unwrap();
        dispatcher.tick().unwrap();
        dispatcher.settle();
        self.world
            .store
            .open_conditions()
            .unwrap()
            .into_iter()
            .map(|open| open.name)
            .collect()
    }

    fn stalled(&self) -> bool {
        self.watch().contains(&format!("stall:{}", self.ticket))
    }
}

impl Drop for Waiting {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const RUNNING: (&str, CheckState, bool) = ("shards", CheckState::Pending, false);
/// The required check, not yet created.
const REQUIRED: (&str, CheckState, bool) = ("ci", CheckState::Pending, true);

#[test]
fn a_running_check_holds_the_stall_while_the_required_one_is_not_created() {
    let mut waiting = Waiting::new();
    waiting.checks(&[RUNNING, REQUIRED]);
    waiting.pass();
    waiting.at(50);
    waiting.pass();
    assert!(
        yard::conductor::checks_queued(&waiting.world.store.events(waiting.ticket).unwrap()),
        "the stored wait is ci_queued"
    );
    assert!(!waiting.stalled());
}

#[test]
fn a_head_whose_pending_checks_are_all_queued_stalls_at_45_minutes() {
    let mut waiting = Waiting::new();
    waiting.checks(&[("shards", CheckState::Pending, true), REQUIRED]);
    waiting.pass();
    waiting.at(44);
    waiting.pass();
    assert!(!waiting.stalled());
    waiting.at(45);
    waiting.pass();
    assert!(waiting.stalled());
}

#[test]
fn a_pending_yard_verdict_does_not_hide_a_queued_heads_stall() {
    use yard::ports::github::{Check, CommitRun, RunAttempt};

    let mut waiting = Waiting::new();
    waiting.checks(&[("shards", CheckState::Pending, true), REQUIRED]);
    waiting.world.code_host.put_commit_run(
        "c1",
        CommitRun {
            workflow: "yard".to_string(),
            run: RunAttempt { run: 1, attempt: 1 },
            event: "pull_request".to_string(),
            status: "queued".to_string(),
            conclusion: None,
        },
    );
    super::ci_verdict::verdict_conductor(&waiting.world)
        .run(waiting.ticket)
        .unwrap();
    assert!(
        waiting
            .world
            .code_host
            .ci_statuses()
            .iter()
            .any(|(_, state, _)| state == "pending")
    );
    // A raw PR read echoes yardd's posted commit status. Commit statuses
    // carry no run and no queued bit, unlike the still-queued Actions jobs.
    let mut snapshot = waiting.world.code_host.fetch_pr(REPO, PrNumber(1)).unwrap();
    snapshot.checks.push(Check {
        name: "yard/ci".to_string(),
        state: CheckState::Pending,
        run: None,
        queued: false,
        platform: None,
        conclusion: None,
    });
    waiting
        .world
        .code_host
        .set_pr(PrNumber(1), snapshot)
        .unwrap();
    for minute in [1, 10, 30, 44, 45, 50] {
        waiting.at(minute);
        let mut conductor = super::ci_verdict::verdict_conductor(&waiting.world);
        conductor.config_mut().waits.ci_minutes = 60;
        conductor.run(waiting.ticket).unwrap();
        assert_eq!(waiting.stalled(), minute >= 45, "minute {minute}");
    }
}

#[test]
fn a_check_still_running_past_ci_minutes_is_alerted_by_ci_and_then_stalls() {
    let mut waiting = Waiting::new();
    let repo = waiting.world.store.ticket(waiting.ticket).unwrap().repo;
    let ci = format!("ci:{repo}");
    waiting.checks(&[("ci", CheckState::Pending, false)]);
    for minute in [0, 40, 60] {
        waiting.at(minute);
        waiting.pass();
    }
    let alerts: Vec<String> = waiting
        .world
        .store
        .posts_since(yard::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.sender == "yardd" && post.kind == yard::store::PostKind::Alert)
        .map(|post| post.body)
        .filter(|body| body.contains(&ci))
        .collect();
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(
        alerts[0].contains("ci (run 1 on ubuntu-latest)"),
        "{alerts:?}"
    );
    let open = waiting.watch();
    assert!(open.contains(&ci), "{open:?}");
    assert!(
        !open.contains(&format!("stall:{}", waiting.ticket)),
        "{open:?}"
    );
    // Once `ci:<repo>` is 45 minutes old it holds the stall no longer, and
    // the run, still read as running, holds nothing either.
    waiting.at(105);
    waiting.pass();
    assert!(waiting.stalled());
}

#[test]
fn a_running_check_not_read_for_45_minutes_no_longer_holds_the_stall() {
    let mut waiting = Waiting::new();
    waiting.checks(&[("ci", CheckState::Pending, false)]);
    waiting.pass();
    waiting.at(10);
    waiting.pass();
    waiting.at(54);
    assert!(!waiting.stalled());
    waiting.at(55);
    assert!(waiting.stalled());
}

#[test]
fn the_stall_counts_from_the_last_read_that_showed_a_check_running() {
    let mut waiting = Waiting::new();
    waiting.checks(&[RUNNING, REQUIRED]);
    waiting.pass();
    waiting.at(50);
    waiting.pass();
    let record = waiting.world.record(waiting.ticket);
    waiting.at(51);
    waiting.checks(&[("shards", CheckState::Passed, false), REQUIRED]);
    waiting.pass();
    assert_eq!(waiting.world.record(waiting.ticket), record);
    assert!(!waiting.stalled());
    waiting.at(94);
    assert!(!waiting.stalled());
    waiting.at(95);
    assert!(waiting.stalled());
}
