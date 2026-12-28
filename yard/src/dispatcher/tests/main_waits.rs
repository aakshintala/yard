//! `main:` commitments fire once main passes at their commit or a later one.

use std::sync::Mutex;

use super::*;
use crate::conductor::MainSince;
use crate::ports::PortError;
use crate::ports::clock::fake::FakeClock;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::github::{CommitCi, GitHub, WorkflowRun};
use crate::store::{PostFilter, PostKind};
use crate::types::CommitSha;

struct Main(Arc<Mutex<FakeCodeHost>>);

impl Lanes for Main {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket to launch")
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn main_since(
        &self,
        repo: &str,
        shas: &[&str],
        counted: &[String],
    ) -> Result<Vec<MainSince>, ConductorError> {
        let github = self.0.lock().unwrap();
        Ok(crate::conductor::main_since(&*github, repo, shas, counted)?)
    }

    fn workflow_run(&self, repo: &str, run: i64) -> Result<Option<WorkflowRun>, ConductorError> {
        // Run 9 stands for one GitHub is too busy to answer about.
        if run == 9 {
            return Err(ConductorError::Port(PortError::RateLimited {
                port: "github",
                wait: std::time::Duration::from_secs(1),
                message: "busy".to_string(),
                held_by: crate::ports::HeldBy::Port,
            }));
        }
        Ok(self.0.lock().unwrap().workflow_run(repo, run)?)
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

#[test]
fn a_wait_on_main_fires_on_a_pass_at_or_after_its_commit_and_not_on_a_failure() {
    let (config, _dir) = config("main-waits");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let github = Arc::new(Mutex::new(FakeCodeHost::new()));
    let lanes = Arc::new(Main(github.clone()));
    let dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    let sha = |c: &str| CommitSha(c.repeat(40));
    let failed = || CommitCi::Ended("failure".to_string());
    let history = |commits: Vec<(CommitSha, CommitCi)>| {
        github.lock().unwrap().set_history(commits);
        dispatcher.fire_main_waits();
    };
    for c in ["a", "b", "d"] {
        let trigger = format!("main:example/widgets:green:{}", c.repeat(7));
        dispatcher
            .store
            .add_commitment("scout", &trigger, "go on", 20)
            .unwrap();
    }
    // Each `due` post's commit waited for and result, oldest first.
    let told = || -> Vec<(String, String)> {
        let filter = PostFilter {
            addressee: "scout",
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        };
        let posts = dispatcher.store.read_posts(&filter).unwrap();
        posts
            .iter()
            .map(|post| {
                let mut lines = post.body.lines().rev();
                let result = lines.next().unwrap().to_string();
                let trigger = lines.next().unwrap();
                (trigger[trigger.len() - 7..].to_string(), result)
            })
            .collect()
    };
    let passed =
        |waited: &str, at: &str| (waited.repeat(7), format!("main passed at {}", at.repeat(7)));

    history(vec![(sha("a"), failed())]);
    assert!(told().is_empty());

    // It passes at `a`; `b` failed after it, and `d` is not yet green.
    history(vec![
        (sha("d"), CommitCi::Running("queued".to_string())),
        (sha("b"), failed()),
        (sha("a"), CommitCi::Green),
    ]);
    assert_eq!(told(), [passed("a", "a")]);

    // A later commit passes: `b` is told of it, once. `d` came after it.
    history(vec![
        (sha("d"), failed()),
        (sha("c"), CommitCi::Green),
        (sha("b"), failed()),
        (sha("a"), CommitCi::Green),
    ]);
    // A force push drops `d`: a pass on the history that replaced it is not
    // one at `d` or later.
    history(vec![(sha("c"), CommitCi::Green), (sha("b"), failed())]);
    assert_eq!(told(), [passed("a", "a"), passed("b", "c")]);

    // Only `d` passed, and main went on by more than a page of commits
    // before it was read again.
    let mut long: Vec<_> = (0..150)
        .map(|n| (CommitSha(format!("{n:040}")), failed()))
        .collect();
    long.push((sha("d"), CommitCi::Green));
    long.push((sha("c"), failed()));
    history(long);
    assert_eq!(
        told(),
        [passed("a", "a"), passed("b", "c"), passed("d", "d")]
    );
}

#[test]
fn a_merge_hold_on_main_clears_once_main_passes_at_its_commit() {
    let (config, _dir) = config("main-holds");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let github = Arc::new(Mutex::new(FakeCodeHost::new()));
    let lanes = Arc::new(Main(github.clone()));
    let dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    let store = &dispatcher.store;
    let held = crate::store::testing::ticket(store, "one", &[]).id;
    let trigger = format!("main:example/widgets:green:{}", "a".repeat(7));
    store
        .set_merge_hold_until(held, "scout", Some("main"), &trigger, &[])
        .unwrap();
    let after = |ci: CommitCi| {
        let commit = CommitSha("a".repeat(40));
        github.lock().unwrap().set_history(vec![(commit, ci)]);
        dispatcher.fire_main_waits();
        store.settle_merge_holds(&[]).unwrap();
        store.merge_hold(held).unwrap().is_some()
    };
    assert!(after(CommitCi::Ended("failure".to_string())));
    assert!(!after(CommitCi::Green));
}

#[test]
fn a_wait_on_a_run_fires_once_with_how_it_ended_or_that_it_cannot_be_read() {
    let (config, _dir) = config("run-waits");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let github = Arc::new(Mutex::new(FakeCodeHost::new()));
    let lanes = Arc::new(Main(github.clone()));
    let dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(1))).unwrap();
    let put = |id: i64, conclusion: Option<&str>| {
        let run = WorkflowRun {
            id,
            attempt: 1,
            event: "workflow_dispatch".to_string(),
            branch: "main".to_string(),
            status: conclusion
                .map_or("in_progress", |_| "completed")
                .to_string(),
            conclusion: conclusion.map(str::to_string),
            created_at: Timestamp(0),
            url: format!("https://example.test/runs/{id}"),
        };
        github.lock().unwrap().put_workflow_run("load.yml", run);
    };
    // Run 4 is never there, as a deleted one.
    for id in [1, 2, 3, 4, 9] {
        let trigger = format!("run:example/widgets:{id}:ended");
        dispatcher
            .store
            .add_commitment("scout", &trigger, "go on", 20)
            .unwrap();
    }
    let told = || -> Vec<String> {
        let filter = PostFilter {
            addressee: "scout",
            after: 0,
            kind: Some(PostKind::Due),
            open_questions: false,
        };
        let posts = dispatcher.store.read_posts(&filter).unwrap();
        posts.iter().map(|post| post.body.clone()).collect()
    };
    for id in [1, 2, 3] {
        put(id, None);
    }
    dispatcher.fire_run_waits();
    assert_eq!(told().len(), 1, "only the missing run: {:?}", told());
    assert!(told()[0].contains("run 4 of example/widgets can't be read"));

    put(1, Some("success"));
    put(2, Some("failure"));
    put(3, Some("cancelled"));
    dispatcher.fire_run_waits();
    dispatcher.fire_run_waits();
    let told = told();
    assert_eq!(told.len(), 4, "{told:?}");
    for (post, (id, conclusion)) in
        told[1..]
            .iter()
            .zip([(1, "success"), (2, "failure"), (3, "cancelled")])
    {
        let line = format!("run {id} ended: {conclusion}, https://example.test/runs/{id}");
        assert!(post.contains(&line), "{post}");
    }
}
