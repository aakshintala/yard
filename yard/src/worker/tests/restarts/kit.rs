//! The restart suite's kit for the cases that need a pass (t-980): a gate on
//! any model job of a lane on a worker host, a runner through which yardd
//! dies where a case says, a yardd started again on the lane's store and
//! config, and the asserts t-934 ends every case with.

use super::*;
use crate::ports::git::Git;
use crate::ports::job_runner::{Description, JobOutput};

/// The check every case's repo runs: the build's widget is there.
pub(super) const CHECK: &str = "test -f widget.txt";

/// The most passes a yardd started again gets to push or park the ticket.
const PASSES: usize = 4;

/// The shell lines of a job held at `go`'s gate: it writes its pid to
/// `go.pid` as it reaches the gate, waits until `go` exists or its directory
/// is gone, and, stopped by a TERM, writes `go.cancelled` and ends.
pub(super) fn gate_lines(go: &Path) -> String {
    let cancelled = go.with_extension("cancelled");
    let pid = go.with_extension("pid");
    let dir = go.parent().unwrap();
    format!(
        "trap 'touch {cancelled:?}; exit 143' TERM\n  \
         echo $$ > {pid:?}.tmp && mv {pid:?}.tmp {pid:?}\n  \
         while [ -d {dir:?} ] && [ ! -f {go:?} ]; do sleep 0.05; done"
    )
}

/// [`FAKE_CLAUDE`] with the gate at the start of the branch that answers
/// prompts matching `pattern`.
fn gated_branch(pattern: &str, go: &Path) -> String {
    let branch = format!("{pattern}) ");
    assert!(FAKE_CLAUDE.contains(&branch), "no branch {branch}");
    FAKE_CLAUDE.replacen(&branch, &format!("{branch}{}\n  ", gate_lines(go)), 1)
}

/// The job a case holds at its gate while it kills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Held {
    Build,
    Questions,
    Check,
    Fix,
}

impl Held {
    pub(super) fn kind(self) -> JobKind {
        match self {
            Held::Build => JobKind::Build,
            Held::Questions => JobKind::Questions,
            Held::Check => JobKind::Check,
            Held::Fix => JobKind::Fix,
        }
    }

    /// A lane on a worker host whose first job of this kind waits at
    /// `gate`; `relayed` as [`Lane::open`].
    pub(super) fn lane(self, name: &str, gate: &Gate, relayed: bool) -> Lane {
        let go = gate.go();
        let (harness, check) = match self {
            Held::Build => (gate.harness(), CHECK.to_string()),
            Held::Questions => (gated_branch("*'# Questions on'*", &go), CHECK.to_string()),
            Held::Fix => (
                gated_branch("*'Fix review findings'*", &go),
                CHECK.to_string(),
            ),
            // A check is the repo's command, not the model: the gate is in it.
            Held::Check => (
                FAKE_CLAUDE.to_string(),
                format!("{}\n{CHECK}", gate_lines(&go)),
            ),
        };
        Lane::open(name, &check, &harness, relayed)
    }
}

/// The lane's runner, through which yardd dies where a case says: in the
/// wait on a job of `in_wait`'s kind, so the job runs on unread, or as it
/// starts a job of `at_start`'s kind, between steps. With `asks`, the
/// question pass asks one question, so the ticket parks.
pub(super) struct Kill<'a> {
    pub jobs: &'a dyn JobRunner,
    pub in_wait: Option<JobKind>,
    pub at_start: Option<JobKind>,
    pub asks: bool,
}

impl Kill<'_> {
    /// Die, as yardd killed here would: the pass writes nothing more. A
    /// panic, not an error the pass could handle and record.
    fn dies(&self, key: &str, at: Option<JobKind>) {
        if at.is_some() && crate::worker::config::key_kind(key) == at {
            panic!("{KILLED} at {key}");
        }
    }
}

/// What a [`Kill`] panics with.
const KILLED: &str = "yardd was killed";

impl JobRunner for Kill<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<crate::ports::job_runner::Pick> {
        self.jobs.pick(spec)
    }
    fn start(&self, key: &str, spec: &JobSpec) -> Result<JobHandle, PortError> {
        self.dies(key, self.at_start);
        self.jobs.start(key, spec)
    }
    fn find(&self, key: &str) -> Result<Option<JobHandle>, PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), PortError> {
        self.jobs.stop(key)
    }
    fn wait(&self, job: &JobHandle) -> Result<JobState, PortError> {
        self.dies(&job.0, self.in_wait);
        self.jobs.wait(job)
    }
    fn wait_for(&self, job: &JobHandle, timeout: Duration) -> Result<Option<JobState>, PortError> {
        self.dies(&job.0, self.in_wait);
        self.jobs.wait_for(job, timeout)
    }
    fn result(&self, job: &JobHandle) -> Result<JobResult, PortError> {
        let mut result = self.jobs.result(job)?;
        if self.asks && crate::worker::config::key_kind(&job.0) == Some(JobKind::Questions) {
            result.output = JobOutput::Questions {
                questions: vec!["Refuse a fourth item or drop the oldest?".to_string()],
                description: Description::Ok,
                warning: None,
                estimate: Some(100),
                split: Vec::new(),
            };
        }
        Ok(result)
    }
    fn reported_tokens(&self, job: &JobHandle) -> Result<Option<u64>, PortError> {
        self.jobs.reported_tokens(job)
    }
    fn tools(&self, job: &JobHandle) -> Option<crate::worker::protocol::JobTools> {
        self.jobs.tools(job)
    }
    fn check_command(&self) -> Option<Vec<String>> {
        self.jobs.check_command()
    }
    fn ends_through_tool(&self, kind: JobKind) -> bool {
        self.jobs.ends_through_tool(kind)
    }
    fn can_resume(&self, job: &JobHandle) -> bool {
        self.jobs.can_resume(job)
    }
    fn recorded_by(&self, kind: JobKind) -> Option<String> {
        self.jobs.recorded_by(kind)
    }
    fn resume(
        &self,
        key: &str,
        from: &JobHandle,
        spec: &JobSpec,
        prompt: &str,
    ) -> Result<JobHandle, PortError> {
        self.jobs.resume(key, from, spec, prompt)
    }
}

/// One pass over the lane's ticket through `jobs` (wrapped in
/// [`EndsItself`] and a [`Kill`] that kills nothing), `git` and `shared`:
/// the pass's outcome, or its error, as text.
fn pass_on(
    lane: &Lane,
    jobs: &RemoteJobRunner,
    git: &dyn Git,
    shared: &Shared,
    kill: impl FnOnce(&dyn JobRunner) -> Kill<'_>,
) -> String {
    use crate::service::{Ports, run_pass};
    let ends = EndsItself {
        jobs,
        store: &lane.store,
        ticket: lane.ticket,
        spacing: &lane.spacing,
    };
    let jobs = kill(&ends);
    let ports = Ports {
        store: &lane.store,
        github: &lane.github,
        jobs: &jobs,
        git,
    };
    match run_pass(ports, &lane.config, shared, "lane-host", lane.ticket) {
        Ok(report) => format!("{:?}", report.outcome),
        Err(error) => format!("error: {error:?}"),
    }
}

/// A runner that kills nothing, with `asks` as [`Kill::asks`].
pub(super) fn lives(asks: bool) -> impl FnOnce(&dyn JobRunner) -> Kill<'_> {
    move |jobs| Kill {
        jobs,
        in_wait: None,
        at_start: None,
        asks,
    }
}

/// One pass on the lane's own yardd.
pub(super) fn lane_pass(lane: &Lane, asks: bool) -> String {
    pass_on(lane, &lane.jobs, &lane.git, &lane.shared, lives(asks))
}

/// A pass on the lane's own yardd that dies where `in_wait` and `at_start`
/// say, as [`Kill`].
pub(super) fn pass_dying(lane: &Lane, in_wait: Option<JobKind>, at_start: Option<JobKind>) {
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        pass_on(lane, &lane.jobs, &lane.git, &lane.shared, |jobs| Kill {
            jobs,
            in_wait,
            at_start,
            asks: false,
        })
    }));
    let said = match died {
        Ok(said) => said,
        Err(panic) => match panic.downcast_ref::<String>() {
            Some(said) if said.starts_with(KILLED) => return,
            _ => std::panic::resume_unwind(panic),
        },
    };
    panic!("the pass did not die but ended {said}: {:?}", lane.names());
}

/// The key of the ticket's one job of `kind` the store has unfinished,
/// with its handle recorded: the job a dead pass left running.
pub(super) fn running(store: &Store, ticket: TicketId, kind: JobKind) -> Option<String> {
    let jobs = store.jobs(ticket).unwrap();
    let mut running = jobs
        .into_iter()
        .filter(|job| job.kind == kind && job.handle.is_some() && job.state.is_none());
    let job = running.next()?;
    assert!(running.next().is_none(), "two {kind:?} jobs run");
    Some(job.key)
}

/// A yardd started again on the lane's config and store: new memory, a
/// new address.
pub(super) struct Yardd {
    pub shared: Arc<Shared>,
    pub addr: String,
    jobs: RemoteJobRunner,
    git: crate::ports::git::remote::RemoteGit,
}

impl Yardd {
    /// A new yardd listening for the lane's worker; the worker has not
    /// reached it yet.
    pub(super) fn listen(lane: &Lane) -> Yardd {
        let shared = Arc::new(Shared::new(1));
        shared.lock().awaiting.insert("lane-host".to_string());
        shared.slots("lane-host").set_clock(lane.spacing.clone());
        let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = tcp.local_addr().unwrap().to_string();
        let listener = Listener {
            config: crate::config::Live::from(lane.config.clone()),
            yard: yard_binary(),
            shared: shared.clone(),
            silence: crate::service::workers::SILENCE,
            register_timeout: crate::service::workers::REGISTER_TIMEOUT,
        };
        std::thread::spawn(move || listener.serve(tcp));
        let live = crate::cli::live_ports(
            &lane.config,
            &yard_binary(),
            Some("example/widgets"),
            &Default::default(),
        )
        .unwrap();
        let jobs = RemoteJobRunner {
            lane_token: no_lane_token(),
            workers: shared.workers.clone(),
            host: "lane-host".to_string(),
            policy: live.jobs,
            review: None,
            order_review: None,
            send_mid_run: true,
        };
        let git = crate::ports::git::remote::RemoteGit {
            lane_token: no_lane_token(),
            workers: shared.workers.clone(),
            host: "lane-host".to_string(),
            main: "main".to_string(),
            home: live.git,
        };
        Yardd {
            shared,
            addr,
            jobs,
            git,
        }
    }

    /// [`Yardd::listen`], with the lane's relay sending its worker to the
    /// new yardd; once the worker has registered and sent its capacity.
    pub(super) fn start(lane: &Lane) -> Yardd {
        let yardd = Yardd::listen(lane);
        lane.relay.as_ref().unwrap().cut(Some(&yardd.addr));
        yardd.registered();
        yardd
    }

    /// Wait until a worker has registered with this yardd and sent its
    /// first capacity.
    pub(super) fn registered(&self) {
        wait_until("the worker to register with the new yardd", || {
            self.shared.lock().awaiting.is_empty()
                && self
                    .shared
                    .workers
                    .get("lane-host")
                    .is_some_and(|c| c.capacity().is_some())
        });
    }

    /// One pass over the lane's ticket on this yardd.
    pub(super) fn pass(&self, lane: &Lane, asks: bool) -> String {
        pass_on(lane, &self.jobs, &self.git, &self.shared, lives(asks))
    }

    /// Passes over the lane's ticket until it is pushed or parked.
    pub(super) fn settle(&self, lane: &Lane, asks: bool) -> Vec<String> {
        settle(lane, || self.pass(lane, asks))
    }
}

/// Run `pass` until the lane's ticket is pushed or parked, at most
/// [`PASSES`] times; each pass's outcome.
pub(super) fn settle(lane: &Lane, mut pass: impl FnMut() -> String) -> Vec<String> {
    let mut said = Vec::new();
    while said.len() < PASSES && standing(lane).is_none() {
        said.push(pass());
    }
    said
}

/// Where the lane's ticket stands: `pushed`, or the stop (a park) yardd's
/// dispatcher stands it down for; `None` while it is still moving.
fn standing(lane: &Lane) -> Option<String> {
    let events = lane.events();
    // A stopped ticket gets no pass from yardd's dispatcher.
    if let Some(stop) = crate::dispatcher::stopped(&events) {
        return Some(stop.to_string());
    }
    events
        .iter()
        .any(|event| event.name == "push.done")
        .then(|| "pushed".to_string())
}

/// What t-934 says must hold after a restart: no job of the ticket stays
/// running, none of the passes since repeats an error, and the ticket is
/// moving (pushed) or parked with a reason.
pub(super) fn assert_settled(lane: &Lane, passes: &[String]) {
    let names = lane.names();
    let jobs = lane.store.jobs(lane.ticket).unwrap();
    let running: Vec<_> = jobs.iter().filter(|job| job.state.is_none()).collect();
    assert!(
        running.is_empty(),
        "jobs still running: {running:?}\n{names:?}"
    );
    let errors: Vec<_> = passes
        .iter()
        .filter(|said| said.starts_with("error"))
        .collect();
    let mut once = errors.clone();
    once.sort();
    once.dedup();
    assert_eq!(once.len(), errors.len(), "a pass error repeats: {passes:?}");
    let parked = lane
        .events()
        .into_iter()
        .rfind(|event| event.name == "parked");
    match standing(lane) {
        Some(at) if at == "pushed" => {}
        Some(stop) => {
            assert_eq!(stop, "parked", "{names:?}");
            let park = parked.unwrap();
            assert!(
                park.payload["reason"]
                    .as_str()
                    .is_some_and(|r| !r.is_empty()),
                "a park with no reason: {park:?}"
            );
        }
        None => panic!("the ticket is neither pushed nor parked: {passes:?}\n{names:?}"),
    }
}

/// What the job's copied `exit` file says, next to the log yardd recorded.
pub(super) fn exit_marker(job: &crate::store::Job) -> String {
    let log = PathBuf::from(job.log.as_deref().unwrap_or_default());
    fs::read_to_string(log.with_file_name("exit")).unwrap_or_default()
}

/// worker.md section 5: the job `key` outlived the restart and succeeded,
/// or ended `lost` and a later job of its kind ran in its place and
/// succeeded. Its record, so a case can say which.
pub(super) fn assert_outlived_or_reran(lane: &Lane, key: &str) -> crate::store::Job {
    let jobs = lane.store.jobs(lane.ticket).unwrap();
    let at = jobs.iter().position(|job| job.key == key).unwrap();
    let job = jobs[at].clone();
    if job.state == Some(JobState::Succeeded) {
        return job;
    }
    assert_eq!(job.state, Some(JobState::Failed), "{job:?}");
    let lost = exit_marker(&job).trim() == "lost"
        || job
            .log
            .as_deref()
            .is_some_and(|log| log.starts_with("lost"));
    assert!(lost, "{key} failed but not as lost: {job:?}");
    let rerun = jobs[at + 1..]
        .iter()
        .find(|later| later.kind == job.kind && later.state == Some(JobState::Succeeded));
    assert!(
        rerun.is_some(),
        "{key} ended {:?} ({}) and no job of its kind ran again: {:?}",
        job.state,
        exit_marker(&job).trim(),
        lane.names()
    );
    job
}
