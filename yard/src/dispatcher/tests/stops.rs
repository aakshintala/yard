//! Placement reads dispatch stops for the step a ticket is at, under the
//! node its configured pipeline runs it as (models.md, amendment 2026-12-11).

use super::*;
use crate::conductor::pipeline_load::{self, PipelineSetting};
use crate::ports::git::Worktree;
use crate::ports::job_runner::{JobModel, Pick, QuotaView};
use crate::store::testing::ticket;
use crate::types::{JobId, Tier};

/// Today's default pipeline with its code review named `audit`.
const AUDIT_PIPELINE: &str = r#"
[pipeline.audited]
rounds_node = "fix"

[pipeline.audited.questions]
type = "job"
brief = "questions"
done = "diagnose"

[pipeline.audited.diagnose]
type = "job"
brief = "diagnose"
when = "diagnose_first"
done = "build"

[pipeline.audited.build]
type = "job"
brief = "build"
done = "check"

[pipeline.audited.check]
type = "check"
pass = "publish"
fail = "repair"

[pipeline.audited.repair]
type = "job"
brief = "repair"
limit = { park = 2, reason = "job_failed" }
done = "check"

[pipeline.audited.publish]
type = "publish"
done = "wait_ci"

[pipeline.audited.wait_ci]
type = "wait_ci"
pass = "audit"

[pipeline.audited.audit]
type = "review"
kind = "code"
approved = "behaviour_review"
findings = "behaviour_review"

[pipeline.audited.behaviour_review]
type = "review"
kind = "behaviour"
approved = "merge"
findings = "fix"

[pipeline.audited.fix]
type = "job"
brief = "fix"
limit = { alert = 4, park = 6, reason = "round_limit" }
done = "check"

[pipeline.audited.merge]
type = "merge"
"#;

/// Lanes whose hosts refuse no harness, and whose pick finds no entry of a
/// list when a stop keeps one out.
struct Stoppable;

impl Lanes for Stoppable {
    fn pass(&self, id: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        Failing.pass(id, shared)
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn harness_gap(&self, _: &Store, _: TicketId, _: &str, _: JobKind, _: Tier) -> Option<bool> {
        Some(false)
    }

    fn pick(
        &self,
        _: &Store,
        _: TicketId,
        _: &str,
        _: JobKind,
        _: Tier,
        quota: &QuotaView,
    ) -> Option<Pick> {
        Some(Pick {
            paces: Vec::new(),
            chosen: quota
                .stopped
                .is_empty()
                .then(|| JobModel::of("m", "family")),
            skipped: Vec::new(),
            list: Vec::new(),
            marked: Vec::new(),
            harness_gap: false,
        })
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }
}

struct Rig {
    dispatcher: Dispatcher,
    store: Store,
    ticket: Ticket,
    host: String,
    _dir: TempDir,
}

impl Rig {
    /// A ticket of a repo that runs the `audited` pipeline, at `node` of it
    /// with a worktree (`None`: not started), and the first host.
    fn new(name: &str, node: Option<&str>) -> Rig {
        let (mut config, dir, host) = two_hosts(name);
        config.pipelines = pipeline_load::load(AUDIT_PIPELINE).unwrap();
        for repo in config.repos.values_mut() {
            repo.pipeline = Some(PipelineSetting::One("audited".to_string()));
        }
        let clock: Arc<dyn Clock> =
            Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)));
        let store = Store::open(&config.database, clock.clone())
            .unwrap()
            .with_routing(crate::store::testing::team());
        let ticket = ticket(&store, "a", &[]);
        if let Some(node) = node {
            let record = [
                Event::Claimed {
                    holder: crate::service::holder(&host),
                    worktree: Worktree {
                        path: dir.path().join("wt"),
                        branch: "yard/a".to_string(),
                    },
                },
                Event::TicketPlaced {
                    node: node.to_string(),
                    by: "role".to_string(),
                    decision: "D-1".to_string(),
                    after_job: None,
                },
            ];
            for event in record {
                let (name, payload) = event.to_row().unwrap();
                store.append_event(ticket.id, &name, &payload).unwrap();
            }
        }
        let dispatcher =
            Dispatcher::new(config, clock, Arc::new(Stoppable), Arc::new(Shared::new(4))).unwrap();
        Rig {
            dispatcher,
            store,
            ticket,
            host,
            _dir: dir,
        }
    }

    /// Stop `node` on `host` for model `m`.
    fn stop(&self, host: &str, node: &str) {
        let stop = self
            .store
            .dispatch_failed(host, node, "m", JobId(1), "refused", 1)
            .unwrap();
        assert!(stop.is_some(), "{node} on {host} did not stop");
    }

    fn fit(&self, host: &str) -> Fit {
        let tiers = self.dispatcher.tiers(&self.ticket).unwrap();
        self.dispatcher
            .fit_of(&mut HashMap::new(), &self.ticket, tiers, host)
    }
}

/// A stop under the configured review node `audit` keeps its host out of a
/// ticket at that review, and the other host stays open to it.
#[test]
fn a_stop_under_a_renamed_review_node_keeps_its_host_out() {
    let rig = Rig::new("stop-audit", Some("audit"));
    assert_eq!(rig.fit(&rig.host), Fit::Fits);
    rig.stop(&rig.host, "audit");
    assert_eq!(rig.fit(&rig.host), Fit::Stopped(JobKind::Review));
    assert_eq!(rig.fit("fit-host"), Fit::Fits);
}

/// The built-in node name is not the renamed node: a stop of `code_review`
/// is of a node this pipeline does not run.
#[test]
fn a_stop_of_the_default_review_node_leaves_a_renamed_one_open() {
    let rig = Rig::new("stop-default-name", Some("audit"));
    rig.stop(&rig.host, "code_review");
    assert_eq!(rig.fit(&rig.host), Fit::Fits);
}

/// A stopped review keeps no host from a ticket that has not started: its
/// first job is a question pass, so a build waits on nothing here.
#[test]
fn a_stopped_review_does_not_refuse_a_ticket_that_has_yet_to_build() {
    let rig = Rig::new("stop-new", None);
    rig.stop(&rig.host, "audit");
    rig.stop(&rig.host, "code_review");
    assert_eq!(rig.fit(&rig.host), Fit::Fits);
}

/// Only the step the ticket is at counts: a stopped build keeps a ticket
/// that is at its review off no host.
#[test]
fn a_stopped_build_does_not_refuse_a_ticket_at_its_review() {
    let rig = Rig::new("stop-build", Some("audit"));
    rig.stop(&rig.host, "build");
    assert_eq!(rig.fit(&rig.host), Fit::Fits);
}

/// A bad row in a ticket's record makes its stop target an error, so no
/// host fits it on a partial record (`Fit::Unread`); its tiers read on,
/// with the row logged and counted as dropped (t-1090).
#[test]
fn a_bad_row_leaves_the_fit_unread_and_counts_the_tier_drop() {
    let rig = Rig::new("stop-bad-row", None);
    assert_eq!(rig.fit(&rig.host), Fit::Fits);
    rig.store
        .append_event(
            rig.ticket.id,
            "claim.done",
            &serde_json::json!({"bogus": 1}),
        )
        .unwrap();
    let before = crate::conductor::event_read::dropped_count();
    assert_eq!(rig.fit(&rig.host), Fit::Unread);
    assert!(crate::conductor::event_read::dropped_count() > before);
}

/// A ticket's bad row is its own: two tickets sharing a tick's fit cache
/// answer alike whichever is read first (t-1090).
#[test]
fn a_bad_row_does_not_leak_through_the_shared_fit_cache() {
    let rig = Rig::new("stop-shared-cache", None);
    let bad = ticket(&rig.store, "bad", &[]);
    rig.store
        .append_event(bad.id, "claim.done", &serde_json::json!({"bogus": 1}))
        .unwrap();
    let bad = rig.store.ticket(bad.id).unwrap();
    let good = &rig.ticket;
    let read = |fits: &mut HashMap<String, Fit>, ticket: &Ticket| {
        let tiers = rig.dispatcher.tiers(ticket).unwrap();
        rig.dispatcher.fit_of(fits, ticket, tiers, &rig.host)
    };
    let mut fits = HashMap::new();
    assert_eq!(read(&mut fits, &bad), Fit::Unread);
    assert_eq!(read(&mut fits, good), Fit::Fits);
    let mut fits = HashMap::new();
    assert_eq!(read(&mut fits, good), Fit::Fits);
    assert_eq!(read(&mut fits, &bad), Fit::Unread);
}
