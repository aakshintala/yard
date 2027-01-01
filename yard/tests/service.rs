//! yardd in-process: the dispatcher and the socket server over the fakes,
//! with a clock the test moves.

#[path = "service/closed_peer.rs"]
mod closed_peer;
#[path = "service/cpu.rs"]
mod cpu;
use crate::freer_support;
use crate::hermetic;
#[path = "service/slot_measure.rs"]
mod slot_measure;
#[path = "service/slot_wait.rs"]
mod slot_wait;
#[path = "../src/test_wait.rs"]
mod test_wait;
use test_wait::wait_until;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use serde_json::json;

use yard::cli::{self, Cli, Output};
use yard::conductor::{ConductorError, Report};
use yard::config::Config;
use yard::dispatcher::Dispatcher;

/// The pass-error limit the tests' configs keep: the default.
const MAX_ERRORS: u32 = yard::config::Limits::DEFAULT.pass_errors;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::fake::FakeCodeHost;
use yard::ports::github::{BaseCi, CheckState};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobModel, JobOutput, JobRunner, JobSpec, JobState, Usage};
use yard::service::server::{Request, Response, Server};
use yard::service::{Lanes, Ports, ServiceError, Shared, run_pass, run_pass_reaching};
use yard::store::testing::TicketEvents;
use yard::store::{Caps, Cause, NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

/// Passes over the fakes. One pass at a time: each holds the fakes.
struct FakeLanes {
    /// The order a tick's passes run in, as `World::tick` launched them.
    turns: Turns,
    config: Config,
    /// The config in force, which a reload replaces: each pass reads it.
    live: yard::config::Live,
    clock: Arc<FakeClock>,
    code_host: Mutex<FakeCodeHost>,
    jobs: Mutex<FakeJobRunner>,
    git: Mutex<FakeGit>,
    green: AtomicBool,
    /// How many passes from now end in an error before reaching the conductor.
    errors: AtomicU32,
    /// How many stops of a ticket's jobs from now fail before listing them.
    stop_errors: AtomicU32,
    /// A host whose worker is gone: reading its worktree or stopping a job
    /// there says `HostDown`.
    host_down: Mutex<Option<String>>,
    /// The runner a pass's jobs go to in place of `jobs`: a remote lane
    /// worker's, once a test connects one (`remote_lane`).
    remote: Mutex<Option<yard::ports::job_runner::remote::RemoteJobRunner>>,
    /// How many host checks a pass started on another, connected host.
    far_checks: AtomicU32,
    /// How many of those from now lose their host while the check runs.
    far_losses: AtomicU32,
}

impl Lanes for FakeLanes {
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        let _turn = self.turns.wait(ticket);
        if self.errors.load(Ordering::SeqCst) > 0 {
            self.errors.fetch_sub(1, Ordering::SeqCst);
            return Err(ConductorError::Port(yard::ports::PortError::Failed {
                port: "git",
                message: "cannot lock ref".to_string(),
            }));
        }
        let store = Store::open(&self.config.database, self.clock.clone())?
            .with_routing(self.config.park_routing());
        let github = self.code_host.lock().unwrap();
        let jobs = self.jobs.lock().unwrap();
        let remote = self.remote.lock().unwrap();
        let jobs: &dyn JobRunner = match &*remote {
            Some(remote) => remote,
            None => &*jobs,
        };
        let git = self.git.lock().unwrap();
        let ports = Ports {
            store: &store,
            code_host: &*github,
            jobs,
            git: &*git,
        };
        let host = shared.host_of(ticket, &self.config);
        type OnHost = (Box<dyn yard::ports::git::Git>, Box<dyn JobRunner>);
        // As yardd's own lanes: another host's ports only while its worker
        // is connected, so accepted.
        let other = |other: &str| -> Result<OnHost, yard::ports::PortError> {
            if !yard::dispatcher::connected(&self.live.get(), shared, other) {
                return Err(yard::ports::PortError::HostDown {
                    host: other.to_string(),
                });
            }
            self.far_checks.fetch_add(1, Ordering::SeqCst);
            let jobs = FakeJobRunner::new();
            if self.far_losses.load(Ordering::SeqCst) > 0 {
                self.far_losses.fetch_sub(1, Ordering::SeqCst);
                jobs.drop_host_after_waits(0);
            }
            Ok((Box::new(FakeGit::new()), Box::new(jobs)))
        };
        run_pass_reaching(
            ports,
            &self.live.get(),
            Some(&self.live),
            shared,
            &host,
            ticket,
            Some(&other),
        )
    }

    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, yard::ports::PortError> {
        Ok(Box::new(FakeJobRunner::new()))
    }

    fn main_ci(&self, _repo: &str) -> Result<BaseCi, ConductorError> {
        match self.green.load(Ordering::SeqCst) {
            true => Ok(BaseCi::Green),
            false => Ok(BaseCi::Red),
        }
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, ConductorError> {
        use yard::ports::github::GitHub;
        Ok(self.code_host.lock().unwrap().allows_auto_merge(repo)?)
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<yard::ports::github::WorkflowRun>, ConductorError> {
        use yard::ports::github::GitHub;
        let github = self.code_host.lock().unwrap();
        Ok(github.workflow_runs(repo, workflow, branch)?)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: yard::ports::github::RunAttempt,
    ) -> Result<Vec<yard::ports::github::RunJob>, ConductorError> {
        use yard::ports::github::GitHub;
        let github = self.code_host.lock().unwrap();
        Ok(github.run_jobs(repo, run)?)
    }

    fn stop_jobs(
        &self,
        ticket: TicketId,
        keys: Option<&[String]>,
        shared: &Shared,
    ) -> Result<(), ServiceError> {
        if self.stop_errors.load(Ordering::SeqCst) > 0 {
            self.stop_errors.fetch_sub(1, Ordering::SeqCst);
            return Err(ServiceError::UnknownHost("database is busy".to_string()));
        }
        let store = Store::open(&self.config.database, self.clock.clone())?
            .with_routing(self.config.park_routing());
        let jobs = self.jobs.lock().unwrap();
        let host = &self.config.service.host;
        yard::service::stop_jobs(&store, host, shared, &*jobs, ticket, keys)
    }

    fn stop_job(&self, _ticket: TicketId, key: &str) -> Result<yard::cli::JobStop, ConductorError> {
        self.down()?;
        self.jobs.lock().unwrap().stop(key)?;
        Ok(yard::cli::JobStop::Stopped)
    }

    fn delete_closed(&self, ticket: TicketId) -> Result<(), ConductorError> {
        use yard::ports::git::Git;
        Ok(self
            .git
            .lock()
            .unwrap()
            .delete_closed("example/widgets", ticket)?)
    }

    fn worktree_state(
        &self,
        ticket: TicketId,
    ) -> Result<Option<yard::ports::git::WorktreeState>, ConductorError> {
        use yard::ports::git::Git;
        self.down()?;
        Ok(self.git.lock().unwrap().state("example/widgets", ticket)?)
    }

    fn adopt(
        &self,
        ticket: TicketId,
        by: &str,
        note: &str,
        rewritten: bool,
    ) -> Result<Vec<yard::store::EventRow>, ConductorError> {
        let store = Store::open(&self.config.database, self.clock.clone())?
            .with_routing(self.config.park_routing());
        let github = self.code_host.lock().unwrap();
        let git = self.git.lock().unwrap();
        yard::conductor::adopt(&store, &*git, &*github, ticket, by, note, rewritten)
    }
}

impl FakeLanes {
    fn down(&self) -> Result<(), ConductorError> {
        match self.host_down.lock().unwrap().clone() {
            Some(host) => Err(ConductorError::Port(yard::ports::PortError::HostDown {
                host,
            })),
            None => Ok(()),
        }
    }
}

/// Passes of one tick run in the order the tick launched them. Each pass
/// holds the fakes, so they run one at a time anyway, but left to the
/// threads their order varies, and `FakeGit` has one branch head for every
/// ticket: a pass that runs second sees the first one's commit as its own.
#[derive(Default)]
struct Turns {
    /// `None` outside a tick. In a tick, the launched tickets still to run,
    /// or `None` until the tick has said which they are.
    order: Mutex<Option<Option<std::collections::VecDeque<TicketId>>>>,
    turn: Condvar,
}

impl Turns {
    /// Hold passes until `run` gives their order.
    fn hold(&self) {
        *self.order.lock().unwrap() = Some(None);
    }

    fn run(&self, launched: &[TicketId]) {
        *self.order.lock().unwrap() = Some(Some(launched.iter().copied().collect()));
        self.turn.notify_all();
    }

    fn end(&self) {
        *self.order.lock().unwrap() = None;
        self.turn.notify_all();
    }

    /// Wait for `ticket`'s turn. The turn passes on when the guard drops.
    fn wait(&self, ticket: TicketId) -> Turn<'_> {
        let order = self.order.lock().unwrap();
        let ours = |order: &Option<Option<std::collections::VecDeque<TicketId>>>| match order {
            None => true,
            Some(None) => false,
            Some(Some(queue)) => queue.front().is_none_or(|first| *first == ticket),
        };
        drop(self.turn.wait_while(order, |order| !ours(order)).unwrap());
        Turn(self)
    }
}

struct Turn<'a>(&'a Turns);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut order = self.0.order.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(Some(queue)) = &mut *order {
            queue.pop_front();
        }
        self.0.turn.notify_all();
    }
}

/// A new, empty, owner-only directory under `/tmp`, named for this process,
/// the clock and `name`.
fn private_dir(name: &str) -> PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    for attempt in 0u32.. {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let dir = PathBuf::from("/tmp").join(format!(
            "ys-{}-{nanos:x}{attempt}-{name}",
            std::process::id()
        ));
        match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
            Ok(()) => return dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create {}: {e}", dir.display()),
        }
    }
    unreachable!()
}

/// `text`, the example config and what a test adds, less the example's
/// `[roles]` and its table of flywheel or switchyard where the test adds its
/// own.
fn own_roles(mut text: String) -> String {
    for part in [
        "\n[roles]\nstandup_chair = \"surveyor\"\n",
        "\n[roles.flywheel]\nactivations = false\nratifier = \"surveyor\"\n",
        "\n[roles.switchyard]\nactivations = false\nratifier = \"surveyor\"\n\
         may = [\"workflows\"]\n",
    ] {
        assert!(text.contains(part), "yard.example.toml has no {part}");
        let header = part.split_inclusive(']').next().unwrap_or(part);
        if text.matches(&format!("{header}\n")).count() > 1 {
            text = text.replacen(part, "\n", 1);
        }
    }
    text
}

struct World {
    dir: PathBuf,
    config_path: PathBuf,
    clock: Arc<FakeClock>,
    store: Store,
    lanes: Arc<FakeLanes>,
    shared: Arc<Shared>,
    dispatcher: Dispatcher,
}

impl World {
    fn new(name: &str) -> World {
        World::with(name, |text| text)
    }

    fn with(name: &str, edit: impl FnOnce(String) -> String) -> World {
        // A short root, not `temp_dir()`: a long `TMPDIR` pushes the socket
        // path past the 104-byte `sockaddr_un` limit on macOS. The directory
        // is new (`create_dir` fails on an existing one, so a stale directory
        // of another user is skipped, never reused) and private (0700).
        let dir = private_dir(name);
        // A single-host config: the example is the box's, with a worker. The
        // shared role sweep is off.
        let example = include_str!("../yard.example.toml")
            .replace("worker_token = \"keys/lane-host.token\"\n", "")
            .replace("worker_listen = \"100.64.0.1:7879\"\n", "")
            .replace("sweep_minutes = 15\n", "")
            // These worlds fill a host with tickets waiting on CI, so each
            // keeps its lane; the tests of `ci_released` take this line out.
            .replacen("lanes = 2\n", "lanes = 2\nci_released = 0\n", 1);
        let config_path = dir.join("yard.toml");
        std::fs::write(&config_path, own_roles(edit(example))).unwrap();
        let config = Config::load(&config_path).unwrap();
        let socket = config.service.socket.as_os_str().len();
        assert!(
            socket < 104,
            "socket path is {socket} bytes, over the sockaddr_un limit"
        );
        let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
        let store = Store::open(&config.database, clock.clone())
            .unwrap()
            .with_routing(config.park_routing());
        let lanes = Arc::new(FakeLanes {
            turns: Turns::default(),
            live: config.clone().into(),
            config: config.clone(),
            clock: clock.clone(),
            code_host: Mutex::new(FakeCodeHost::new()),
            jobs: Mutex::new(FakeJobRunner::new()),
            git: Mutex::new(FakeGit::new()),
            green: AtomicBool::new(true),
            errors: AtomicU32::new(0),
            stop_errors: AtomicU32::new(0),
            host_down: Mutex::new(None),
            remote: Mutex::new(None),
            far_checks: AtomicU32::new(0),
            far_losses: AtomicU32::new(0),
        });
        let shared = Arc::new(Shared::new(1));
        let dispatcher =
            Dispatcher::new(config, clock.clone(), lanes.clone(), shared.clone()).unwrap();
        World {
            dir,
            config_path,
            clock,
            store,
            lanes,
            shared,
            dispatcher,
        }
    }

    fn config(&self) -> &Config {
        &self.lanes.config
    }

    fn ticket(&self, title: &str, kind: TicketKind) -> TicketId {
        let new = NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: title.to_string(),
            body: String::new(),
            kind,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        };
        self.store.new_ticket(&new).unwrap().id
    }

    /// One tick, then wait for the passes it launched.
    fn tick(&mut self) -> Vec<TicketId> {
        self.lanes.turns.hold();
        let launched = self.dispatcher.tick();
        self.lanes
            .turns
            .run(launched.as_deref().unwrap_or_default());
        self.dispatcher.settle();
        self.lanes.turns.end();
        launched.unwrap()
    }

    /// Let a changed fake main colour reach the dispatcher without running
    /// ticket passes before the test's next assertion.
    fn observe_main(&mut self, red: bool) {
        self.shared.lock().pause("test".into(), None, Timestamp(0));
        wait_until("main colour", || {
            self.tick();
            self.shared.lock().red.contains("example/widgets") == red
        });
        self.shared.lock().resume();
    }

    fn server(&self) -> Server {
        Server {
            config: self.config().clone().into(),
            clock: self.clock.clone(),
            lanes: self.lanes.clone(),
            shared: self.shared.clone(),
            request_timeout: yard::service::server::REQUEST_TIMEOUT,
            response_timeout: yard::service::server::RESPONSE_TIMEOUT,
        }
    }

    /// Send `args` to the service as the CLI would, without a socket.
    fn ask(&self, args: &[&str]) -> Output {
        let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
        let request = Request {
            command: cli.command,
            stdin: String::new(),
            token: None,
        };
        match self.server().answer(&request) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{error}"),
        }
    }

    fn last_event(&self, ticket: TicketId) -> String {
        // The queue sightings time a wait; they are not how far the ticket got.
        let events = self.store.events(ticket).unwrap();
        let progress = events.iter().rev();
        let mut progress = progress.filter(|event| !event.name.starts_with("ci.queued_"));
        progress.next().unwrap().name.clone()
    }

    /// Show the PR at the newest pushed commit, its checks passed.
    fn pr_green_at_pushed_head(&self) {
        let pushed = self.lanes.git.lock().unwrap().pushed();
        if let Some(head) = pushed.last() {
            let green = FakeCodeHost::snapshot(head, CheckState::Passed);
            let github = self.lanes.code_host.lock().unwrap();
            github.set_pr(yard::types::PrNumber(1), green).unwrap();
        }
    }

    fn pending_ci(&self) {
        let github = self.lanes.code_host.lock().unwrap();
        github.open_with(CheckState::Pending);
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const WAIT: Duration = Duration::from_secs(61);

/// The example config with the repo held to `repo_lanes` lanes on a host that
/// has eight. A test of lane order, whose parked tickets keep their pull
/// requests open, needs this: the repo's open ticket PRs hold new starts at
/// the host's lane count (order.md section 3), so a host of `repo_lanes` lanes
/// would hold every ticket behind a parked one's PR.
fn repo_lanes_of_eight(text: String, repo_lanes: u32) -> String {
    text.replacen("lanes = 2\n", "lanes = 8\n", 1).replacen(
        "[repos.\"example/widgets\"]\n",
        &format!("[repos.\"example/widgets\"]\nlanes = {repo_lanes}\n"),
        1,
    )
}

#[path = "service/lanes.rs"]
mod lanes;

#[path = "service/merge_method.rs"]
mod merge_method;

#[path = "service/main_hold.rs"]
mod main_hold;
use main_hold::{hold_passed, main_holders, mark_fixes_main, pr_green, reports};

#[path = "service/order.rs"]
mod order;
use order::set_priority;

#[path = "service/spend.rs"]
mod spend;
use spend::{FACTOR, paid};

#[path = "service/backup.rs"]
mod backup;

#[path = "service/cli_socket.rs"]
mod cli_socket;
use cli_socket::{cli, question, run_cli};

#[path = "service/slots.rs"]
mod slots;

#[path = "service/board.rs"]
mod board;

#[path = "service/tokens.rs"]
mod tokens;
use tokens::{ask_as, issued, own, refusal};

#[path = "service/enforce.rs"]
mod enforce;
use enforce::{
    coordinator_role, enforcing, enforcing_with, fake_worker, fake_worker_jobs, fake_worker_with,
    fake_worker_with_lanes, lane_token, last_by, park, role_token, role_uid,
};

#[path = "service/role_rows.rs"]
mod role_rows;

#[path = "service/starter_role.rs"]
mod starter_role;

#[path = "service/socket_refusals.rs"]
mod socket_refusals;

#[path = "service/hosts.rs"]
mod hosts;
use hosts::{placed_on, refused, two_hosts};

#[path = "service/moves.rs"]
mod moves;

#[path = "service/unplaced.rs"]
mod unplaced;

#[path = "service/placed_host.rs"]
mod placed_host;

#[path = "service/lane_tokens.rs"]
mod lane_tokens;
use lane_tokens::claimed_lane_token;

#[path = "service/review_files.rs"]
mod review_files;

#[path = "service/job_cap.rs"]
mod job_cap;
use job_cap::job_world;

#[path = "service/release_hold.rs"]
mod release_hold;
use release_hold::{to_flywheel, waits_with};

#[path = "service/workflow_alerts.rs"]
mod workflow_alerts;

#[path = "service/run_mark.rs"]
mod run_mark;

#[path = "service/close_now.rs"]
mod close_now;

#[path = "service/lost_jobs.rs"]
mod lost_jobs;

#[path = "service/remote_lane.rs"]
mod remote_lane;
use remote_lane::remote_lane_world;
