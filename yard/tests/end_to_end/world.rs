//! The world every end-to-end test runs in: the in-memory store and the
//! fakes for GitHub, git and the job runner, and the conductor over them.
//!
//! Holds: the shared harness of `tests/end_to_end/`, no tests.
//!
//! Edit it for: a helper every end-to-end file may use.

use super::*;

pub(crate) const REPO: &str = "example/widgets";
pub(crate) const LEASE: Duration = Duration::from_secs(600);
/// The default window: `ci_start_minutes` of 15.
pub(crate) const CI_START: Duration = Duration::from_secs(15 * 60);

/// A quote of a line that still shows each of `open`, as a Verifier that
/// keeps them open gives (D-203-1).
pub(crate) fn quoted(open: &[FindingId]) -> Vec<(FindingId, yard::ports::job_runner::Quote)> {
    open.iter()
        .map(|id| {
            let quote = yard::ports::job_runner::Quote {
                file: "src/lib.rs".to_string(),
                line: format!("still broken {}", id.0),
                why: "the fix's test does not reach it".to_string(),
            };
            (*id, quote)
        })
        .collect()
}

/// A fresh dir for one world's pass locks.
pub(crate) fn passes_dir(name: &str) -> std::path::PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = hermetic::temp_path(&format!("{name}-{n}"));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.passes);
    }
}

/// The default pipeline with no `wait_ci` `fail` edge, as a repo's own: a
/// CI failure goes to yardd's own CI-fix round, which these tests cover.
pub(crate) fn parking_ci_pipelines() -> yard::conductor::pipeline_load::RepoPipelines {
    use yard::conductor::pipeline::Pipeline;
    static PARKING: std::sync::OnceLock<&'static Pipeline> = std::sync::OnceLock::new();
    let pipeline = PARKING.get_or_init(|| {
        let mut pipeline = Pipeline::default_pipeline().clone();
        pipeline.nodes.retain(|node| node.name != "fix_ci");
        for node in &mut pipeline.nodes {
            node.edges
                .retain(|(outcome, _)| node.name != "wait_ci" || outcome != "fail");
        }
        Box::leak(Box::new(pipeline))
    });
    pipelines_of(pipeline)
}

/// The default pipeline with the `fix_ci` node and its `wait_ci` edge kept
/// and its round limit at 0: a CI failure that stands reaches the
/// `ci_failed` park through the real route.
pub(crate) fn zero_fix_ci_pipelines() -> yard::conductor::pipeline_load::RepoPipelines {
    use yard::conductor::pipeline::Pipeline;
    static ZERO: std::sync::OnceLock<&'static Pipeline> = std::sync::OnceLock::new();
    let pipeline = ZERO.get_or_init(|| {
        let mut pipeline = Pipeline::default_pipeline().clone();
        for node in &mut pipeline.nodes {
            if node.name == "fix_ci" {
                let limit = node.limit.as_mut().expect("fix_ci has a limit");
                limit.alert = None;
                limit.park = 0;
            }
        }
        Box::leak(Box::new(pipeline))
    });
    pipelines_of(pipeline)
}

pub(crate) fn pipelines_of(
    pipeline: &'static yard::conductor::pipeline::Pipeline,
) -> yard::conductor::pipeline_load::RepoPipelines {
    let mut loaded = yard::conductor::pipeline_load::Loaded::default();
    loaded.pipelines.insert("default".to_string(), pipeline);
    yard::conductor::pipeline_load::RepoPipelines {
        loaded,
        setting: None,
    }
}

pub(crate) struct World {
    pub(crate) passes: std::path::PathBuf,
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) store: Store,
    pub(crate) code_host: FakeCodeHost,
    pub(crate) jobs: FakeJobRunner,
    pub(crate) git: FakeGit,
    /// The repo's pipelines: the built-in default unless a test pins one.
    pub(crate) pipelines: yard::conductor::pipeline_load::RepoPipelines,
}

/// Put `pipelines` on `conductor`: the loaded ones in its config, the
/// setting on its repo.
pub(crate) fn use_pipelines(
    conductor: &mut Conductor<'_>,
    pipelines: yard::conductor::pipeline_load::RepoPipelines,
) {
    conductor.config_mut().pipelines = pipelines.loaded;
    conductor.repo_mut().pipeline = pipelines.setting;
}

impl World {
    /// A world whose repo's role, switchyard, takes every park no fixed
    /// route takes (D-1064-1).
    pub(crate) fn new() -> World {
        World::routed(ParkRouting {
            repo_roles: [(REPO.to_string(), "switchyard".to_string())].into(),
            ..crate::team::team()
        })
    }

    /// A world with `routing` as who takes parks and missing-part notes.
    pub(crate) fn routed(routing: ParkRouting) -> World {
        let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
        World {
            passes: passes_dir("e2e"),
            store: Store::in_memory(clock.clone())
                .unwrap()
                .with_routing(routing),
            clock,
            code_host: FakeCodeHost::new(),
            jobs: FakeJobRunner::new(),
            git: FakeGit::new(),
            pipelines: Default::default(),
        }
    }

    /// A world whose repo runs the publish-first order (`PUBLISH_FIRST`).
    pub(crate) fn publish_first() -> World {
        World::new().publishing_first()
    }

    /// This world, its repo running the publish-first order.
    pub(crate) fn publishing_first(mut self) -> World {
        self.pipelines = yard::conductor::pipeline_load::RepoPipelines {
            loaded: yard::conductor::pipeline_load::load(PUBLISH_FIRST).unwrap(),
            setting: Some(yard::conductor::pipeline_load::PipelineSetting::One(
                "publish_first".into(),
            )),
        };
        self
    }

    /// This world with the default pipeline less its `wait_ci` `fail` edge
    /// and `fix_ci` node, the pipeline a repo writes to park a CI failure
    /// with a role (ci-throughput.md, section 3).
    pub(crate) fn zero_fix_ci(mut self) -> World {
        self.pipelines = zero_fix_ci_pipelines();
        self
    }

    pub(crate) fn parking_ci(mut self) -> World {
        self.pipelines = parking_ci_pipelines();
        self
    }

    pub(crate) fn conductor(&self, holder: &str) -> Conductor<'_> {
        self.conductor_over(holder, &self.jobs)
    }

    /// A conductor whose jobs start through `jobs`.
    pub(crate) fn conductor_over<'a>(
        &'a self,
        holder: &str,
        jobs: &'a dyn JobRunner,
    ) -> Conductor<'a> {
        let mut config = yard::conductor::settings::testing::config_leased(REPO, LEASE);
        config.pipelines = self.pipelines.loaded.clone();
        config.repos.get_mut(REPO).unwrap().pipeline = self.pipelines.setting.clone();
        Conductor {
            fresh: None,
            hosts: None,
            others: None,
            store: &self.store,
            code_host: &self.code_host,
            jobs,
            git: &self.git,
            holder: holder.to_string(),
            host: "test-host".to_string(),
            passes: self.passes.clone(),
            repo: REPO.to_string(),
            config: Arc::new(config),
            retake: None,
            told_main_red: Default::default(),
        }
    }

    pub(crate) fn run(&self, ticket: TicketId) -> Report {
        self.conductor("lane-a").run(ticket).unwrap()
    }

    /// Run `ticket` with the conductor's repo's settings changed by `change`.
    pub(crate) fn run_with(
        &self,
        ticket: TicketId,
        change: impl FnOnce(&mut yard::config::Repo),
    ) -> Report {
        let mut conductor = self.conductor("lane-a");
        change(conductor.repo_mut());
        conductor.run(ticket).unwrap()
    }

    pub(crate) fn ticket(&self, kind: TicketKind, blocked_by: &[TicketId]) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind,
            internal: false,
            blocked_by: blocked_by.to_vec(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    /// A task moved onto yard, carrying `moved`.
    pub(crate) fn moved(&self, moved: Moved) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: REPO.to_string(),
            title: "Add the widget".to_string(),
            body: "It should hold three items.".to_string(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket_moved(&new, &moved).unwrap().id
    }

    /// The names in the ticket's record, oldest first.
    /// The ticket's record, less its `placed`, which says where it runs, and
    /// the queue sightings and build baseline, which do not advance the step.
    /// The first test checks `placed`; the adoption test checks the baseline.
    pub(crate) fn record(&self, ticket: TicketId) -> Vec<String> {
        let events = self.store.events(ticket).unwrap();
        let names = events.into_iter().map(|event| event.name);
        // The fake runner picks no model for most kinds, so each of their
        // starts is a `job.started`; production appends one only for a check.
        names
            .filter(|name| {
                name != "placed"
                    && name != "job.started"
                    && name != "build.baseline"
                    && name != "build.start_state"
                    && name != "questions.start_head"
                    && !name.starts_with("ci.queued_")
                    // Before every merge call; `unanswered_merge.rs` reads it.
                    && name != "merge.sent"
                    && name != "merge.answered"
            })
            // A wip save follows every job; `wip_saves` reads them.
            .filter(|name| !name.starts_with("wip."))
            .collect()
    }

    pub(crate) fn job_kinds(&self) -> Vec<JobKind> {
        self.jobs.started().iter().map(|spec| spec.kind).collect()
    }
}

/// A clock that appends `unparked` on its `at`-th read, through a second
/// connection to the same file. The read is the one a CI window check makes
/// after it has read the record, so the unpark lands between the two.
pub(crate) struct UnparkOnRead {
    pub(crate) clock: Arc<FakeClock>,
    pub(crate) reads: AtomicUsize,
    pub(crate) at: usize,
    pub(crate) armed: AtomicBool,
    pub(crate) other: Mutex<Store>,
    pub(crate) ticket: OnceLock<TicketId>,
}

impl Clock for UnparkOnRead {
    fn now(&self) -> Timestamp {
        let armed = self.armed.load(Ordering::SeqCst);
        if armed && self.reads.fetch_add(1, Ordering::SeqCst) + 1 == self.at {
            let ticket = *self.ticket.get().unwrap();
            self.other
                .lock()
                .unwrap()
                .append_event(ticket, "unparked", &serde_json::json!({"by": "test"}))
                .unwrap();
        }
        self.clock.now()
    }
}

/// A world whose record is a file, so a second connection can write to it
/// while the conductor is between its read and its write.
pub(crate) fn racing_world(at: usize) -> (World, Arc<UnparkOnRead>) {
    let dir = passes_dir("race");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("yard.db");
    let clock = Arc::new(FakeClock::new(Timestamp(1_000)));
    let other = Store::open(&path, clock.clone()).unwrap();
    let hook = Arc::new(UnparkOnRead {
        clock: clock.clone(),
        reads: AtomicUsize::new(0),
        at,
        armed: AtomicBool::new(false),
        other: Mutex::new(other),
        ticket: OnceLock::new(),
    });
    let store = Store::open(&path, hook.clone()).unwrap();
    let world = World {
        passes: dir,
        clock,
        store,
        code_host: FakeCodeHost::new(),
        jobs: FakeJobRunner::new(),
        git: FakeGit::new(),
        pipelines: Default::default(),
    };
    (world, hook)
}

pub(crate) fn sha(text: &str) -> CommitSha {
    CommitSha(text.to_string())
}

pub(crate) fn done() -> Report {
    Report {
        outcome: Outcome::Done,
        alerts: Vec::new(),
    }
}
