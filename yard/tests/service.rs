//! yardd in-process: the dispatcher and the socket server over the fakes,
//! with a clock the test moves.

#[path = "service/cpu.rs"]
mod cpu;
#[path = "../src/testing/hermetic.rs"]
mod hermetic;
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
use yard::ports::github::fake::FakeGitHub;
use yard::ports::github::{BaseCi, CheckState};
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobModel, JobOutput, JobRunner, JobSpec, JobState, Usage};
use yard::service::server::{Request, Response, Server};
use yard::service::{Lanes, Ports, ServiceError, Shared, run_pass};
use yard::store::{Caps, Cause, NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

/// Passes over the fakes. One pass at a time: each holds the fakes.
struct FakeLanes {
    /// The order a tick's passes run in, as `World::tick` launched them.
    turns: Turns,
    config: Config,
    clock: Arc<FakeClock>,
    github: Mutex<FakeGitHub>,
    jobs: Mutex<FakeJobRunner>,
    git: Mutex<FakeGit>,
    green: AtomicBool,
    /// How many passes from now end in an error before reaching the conductor.
    errors: AtomicU32,
    /// How many stops of a ticket's jobs from now fail before listing them.
    stop_errors: AtomicU32,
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
        let store = Store::open(&self.config.database, self.clock.clone())?;
        let github = self.github.lock().unwrap();
        let jobs = self.jobs.lock().unwrap();
        let git = self.git.lock().unwrap();
        let ports = Ports {
            store: &store,
            github: &*github,
            jobs: &*jobs,
            git: &*git,
        };
        let host = shared.host_of(ticket, &self.config);
        run_pass(ports, &self.config, shared, &host, ticket)
    }

    fn main_ci(&self, _repo: &str) -> Result<BaseCi, ConductorError> {
        match self.green.load(Ordering::SeqCst) {
            true => Ok(BaseCi::Green),
            false => Ok(BaseCi::Red),
        }
    }

    fn allows_auto_merge(&self, repo: &str) -> Result<bool, ConductorError> {
        use yard::ports::github::GitHub;
        Ok(self.github.lock().unwrap().allows_auto_merge(repo)?)
    }

    fn workflow_runs(
        &self,
        repo: &str,
        workflow: &str,
        branch: &str,
    ) -> Result<Vec<yard::ports::github::WorkflowRun>, ConductorError> {
        use yard::ports::github::GitHub;
        let github = self.github.lock().unwrap();
        Ok(github.workflow_runs(repo, workflow, branch)?)
    }

    fn run_jobs(
        &self,
        repo: &str,
        run: yard::ports::github::RunAttempt,
    ) -> Result<Vec<yard::ports::github::RunJob>, ConductorError> {
        use yard::ports::github::GitHub;
        let github = self.github.lock().unwrap();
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
        let store = Store::open(&self.config.database, self.clock.clone())?;
        let jobs = self.jobs.lock().unwrap();
        let host = &self.config.service.host;
        yard::service::stop_jobs(&store, host, shared, &*jobs, ticket, keys)
    }

    fn stop_job(&self, _ticket: TicketId, key: &str) -> Result<(), ConductorError> {
        Ok(self.jobs.lock().unwrap().stop(key)?)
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
        Ok(self.git.lock().unwrap().state("example/widgets", ticket)?)
    }

    fn adopt(
        &self,
        ticket: TicketId,
        by: &str,
        note: &str,
        rewritten: bool,
    ) -> Result<Vec<yard::store::EventRow>, ConductorError> {
        let store = Store::open(&self.config.database, self.clock.clone())?;
        let github = self.github.lock().unwrap();
        let git = self.git.lock().unwrap();
        yard::conductor::adopt(&store, &*git, &*github, ticket, by, note, rewritten)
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
        // A single-host config: the example is the box's, with a worker.
        let example = include_str!("../yard.example.toml")
            .replace("worker_token = \"keys/lane-host.token\"\n", "")
            .replace("worker_listen = \"100.64.0.1:7879\"\n", "");
        let config_path = dir.join("yard.toml");
        std::fs::write(&config_path, edit(example.to_string())).unwrap();
        let config = Config::load(&config_path).unwrap();
        let socket = config.service.socket.as_os_str().len();
        assert!(
            socket < 104,
            "socket path is {socket} bytes, over the sockaddr_un limit"
        );
        let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let lanes = Arc::new(FakeLanes {
            turns: Turns::default(),
            config: config.clone(),
            clock: clock.clone(),
            github: Mutex::new(FakeGitHub::new()),
            jobs: Mutex::new(FakeJobRunner::new()),
            git: Mutex::new(FakeGit::new()),
            green: AtomicBool::new(true),
            errors: AtomicU32::new(0),
            stop_errors: AtomicU32::new(0),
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
            let green = FakeGitHub::snapshot(head, CheckState::Passed);
            let github = self.lanes.github.lock().unwrap();
            github.set_pr(yard::types::PrNumber(1), green).unwrap();
        }
    }

    fn pending_ci(&self) {
        let github = self.lanes.github.lock().unwrap();
        github.open_with(CheckState::Pending);
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const WAIT: Duration = Duration::from_secs(61);

#[test]
fn passes_launch_up_to_the_lane_cap_and_waits_run_again_later() {
    // The host may run three; a role lowers it to two first.
    let mut world = World::with("cap", |text| text.replace("lanes = 2", "lanes = 3"));
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    // Both wait on CI and keep their claims, so they hold both lanes.
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert_eq!(world.tick(), []);

    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a, b]);

    // A role raises the cap back; the third starts.
    let raised = world.ask(&["caps", "--host", "lane-host", "--lanes", "3"]);
    assert_eq!(raised.text, "lane-host: lanes 3, builds 1, jobs 3");
    assert_eq!(world.tick(), [c]);
}

/// Identities ticket 17: a cap over an in-process host's configured
/// `lanes` and `builds` is kept as asked but never takes effect above them.
#[test]
fn a_cap_over_an_in_process_hosts_config_takes_effect_at_the_config() {
    let mut world = World::new("cap-bound");
    world.pending_ci();
    let [a, b, _c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    let raised = world.ask(&[
        "caps",
        "--host",
        "lane-host",
        "--lanes",
        "9",
        "--builds",
        "7",
    ]);

    assert_eq!(
        raised.text,
        "lane-host: lanes 9, builds 7, jobs 2; in effect lanes 2, builds 1, jobs 2: the host's ceiling"
    );
    assert_eq!(
        world.store.caps("lane-host").unwrap(),
        Some(Caps {
            lanes: 9,
            builds: 7
        })
    );
    assert_eq!(world.tick(), [a, b]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a, b]);
}

/// A held ticket whose last record is a park takes no lane; unparked, it
/// waits for a free lane like a new ticket.
#[test]
fn parked_tickets_take_no_lane_and_an_unparked_one_waits_for_one() {
    let mut world = World::new("parked-lanes");
    world.pending_ci();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    park(&world, b, "job_failed");
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert_eq!(world.tick(), [c, d]);
    let status = world.ask(&["status"]);
    assert!(
        status
            .text
            .contains("\nparked: 2\nholding a lane while parked: t-1, t-2\n"),
        "{}",
        status.text
    );
    assert_eq!(status.value["parked"], json!(["t-1", "t-2"]));

    // c and d hold both lanes: the unparked a waits.
    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [c, d]);
    assert_eq!(world.last_event(a), "unparked");

    // c parks and frees its lane; a takes it.
    park(&world, c, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [d, a]);
    let status = world.ask(&["status"]);
    assert!(
        status
            .text
            .contains("\nparked: 2\nholding a lane while parked: t-2, t-3\n"),
        "{}",
        status.text
    );
}

/// `yard status` counts every park on its `parked:` line and names the
/// parked tickets this host still holds on a line of their own.
#[test]
fn status_counts_every_park() {
    let mut world = World::new("parks-count");
    world.pending_ci();
    let status = world.ask(&["status"]);
    assert!(status.text.contains("\nparked: none\n"), "{}", status.text);
    assert!(!status.text.contains("holding a lane"), "{}", status.text);

    // A park no host holds a lane for counts, and no holding line shows.
    let b = world.ticket("b", TicketKind::Task);
    park(&world, b, "questions");
    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"].as_array().unwrap().len(), 1);
    assert_eq!(status.value["parked"], json!([]));
    assert!(status.text.contains("\nparked: 1\n"), "{}", status.text);
    assert!(!status.text.contains("holding a lane"), "{}", status.text);

    let held = world.ticket("held", TicketKind::Task);
    assert_eq!(world.tick(), [held]);
    park(&world, held, "job_failed");
    let c = world.ticket("c", TicketKind::Task);
    park(&world, c, "ci_failed");

    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"].as_array().unwrap().len(), 3);
    assert_eq!(status.value["parked"], json!([held.to_string()]));
    assert!(
        status.text.contains(&format!(
            "\nparked: 3\nholding a lane while parked: {held}\n"
        )),
        "{}",
        status.text
    );
}

/// `yard status` names each ticket whose merge waits on a second review
/// (move.md, "A second review for named paths") and what it waits for.
#[test]
fn status_names_a_merge_waiting_on_a_second_review() {
    let mut world = World::new("second-review");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world.tick();
    let waiting = yard::store::Waiting::new(yard::store::Reason::Merge)
        .cause("second_review")
        .detail("surveyor's approval of c1 (`yard approve`)");
    assert!(world.store.wait_set(a, &waiting).unwrap());
    let status = world.ask(&["status"]);
    assert_eq!(status.value["second_review"][0]["ticket"], json!(a));
    assert!(
        status.text.contains(&format!(
            "\nmerge waits on a second review: {a}: surveyor's approval of c1 (`yard approve`)\n"
        )),
        "{}",
        status.text
    );
}

/// `yard status` lists every parked ticket with its reason, taker and age
/// under `parks`; `yard park move` hands one to another role; `yard ticket
/// new` records the filer, which takes a `questions` park.
#[test]
fn status_lists_parks_with_taker_and_a_park_move_changes_the_taker() {
    let world = World::new("parks-status");
    let filed = world.ask(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "asks",
        "--by",
        "flywheel",
    ]);
    let asks = TicketId(filed.value["id"].as_str().unwrap()[2..].parse().unwrap());
    let red = world.ticket("red", TicketKind::Task);
    park(&world, asks, "questions");
    world.clock.advance(Duration::from_secs(5 * 60));
    park(&world, red, "ci_failed");
    world.clock.advance(Duration::from_secs(60 * 60));

    let status = world.ask(&["status"]);
    // Parked tickets take no lane.
    assert_eq!(status.value["lanes"]["in_use"], 0);
    let cap = &status.value["lanes"]["cap"];
    assert!(
        status.text.contains(&format!("\nlanes: 0 of {cap}\n")),
        "{}",
        status.text
    );
    let since = |id: TicketId| world.store.events(id).unwrap().last().unwrap().at;
    assert_eq!(
        status.value["parks"],
        json!([
            {"ticket": asks.to_string(), "reason": "questions", "taker": "flywheel", "since": since(asks)},
            {"ticket": red.to_string(), "reason": "ci_failed", "taker": "flywheel", "since": since(red)},
        ])
    );
    assert!(
        status
            .text
            .contains(&format!("\npark: {asks}\tquestions\tflywheel\t1h 5m")),
        "{}",
        status.text
    );
    assert!(
        status
            .text
            .contains(&format!("\npark: {red}\tci_failed\tflywheel\t1h 0m")),
        "{}",
        status.text
    );

    let red_id = red.to_string();
    world.ask(&[
        "park",
        "move",
        &red_id,
        "--to",
        "switchyard",
        "--why",
        "a runner is down",
        "--by",
        "flywheel",
    ]);
    assert_eq!(world.last_event(red), "park.moved");
    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"][1]["taker"], "switchyard");

    world.ask(&["unpark", &red_id, "--by", "switchyard"]);
    let status = world.ask(&["status"]);
    assert_eq!(status.value["parks"].as_array().unwrap().len(), 1);
    let request = Request {
        command: Cli::try_parse_from([
            "yard", "--config", "c", "park", "move", &red_id, "--to", "surveyor", "--why", "x",
            "--by", "flywheel",
        ])
        .unwrap()
        .command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("is not parked"), "{error}"),
        Response::Ok(output) => panic!("moved a ticket that is not parked: {}", output.text),
    }
}

/// Unparked tickets that wait for a lane do not count as taking one, so
/// they do not block each other.
#[test]
fn unparked_tickets_waiting_for_a_lane_do_not_block_one_another() {
    let mut world = World::new("unparked-queue");
    world.pending_ci();
    let [a, b, c, d] = ["a", "b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    park(&world, b, "job_failed");
    assert_eq!(world.tick(), [c, d]);
    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.ask(&["unpark", "t-2", "--by", "flywheel"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [c, d]);

    // One lane frees: one of the two waiting tickets takes it, not neither.
    park(&world, c, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [d, a]);
}

/// A record written after an unpark does not let the ticket past the lane
/// cap.
#[test]
fn an_unparked_ticket_still_waits_for_a_lane_after_a_later_record() {
    let mut world = World::new("unparked-tier");
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b, c]);
    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.ask(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"]);
    assert_eq!(world.last_event(a), "tier.set");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b, c]);
}

/// A parked ticket does not keep its repo to a sweep, nor a parked sweep to
/// itself; unparked, it waits until the sweep, or the ticket beside it, is
/// done.
#[test]
fn a_parked_ticket_does_not_conflict_with_a_sweep_until_unparked() {
    let mut world = World::new("parked-sweep");
    world.pending_ci();
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    let task = world.ticket("task", TicketKind::Task);
    assert_eq!(world.tick(), [sweep]);
    park(&world, sweep, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [task]);

    // The task runs: the unparked sweep may not start beside it.
    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [task]);
    park(&world, task, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);

    let mut world = World::new("parked-task");
    world.pending_ci();
    let task = world.ticket("task", TicketKind::Task);
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    assert_eq!(world.tick(), [task]);
    park(&world, task, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);

    // The sweep runs: the unparked task may not start beside it.
    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);
    park(&world, sweep, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [task]);
}

/// #181: `yard job stop` records who stopped each running job of the
/// ticket, then stops it through the host's runner.
#[test]
fn job_stop_records_the_stop_then_stops_the_tickets_running_job() {
    let world = World::new("job-stop");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();

    let stopped = world.ask(&["job", "stop", "t-1", "--why", "testing"]);

    assert!(
        stopped.text.starts_with("stopped build job"),
        "{}",
        stopped.text
    );
    let events = world.store.events(a).unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.name, "job.stopped");
    assert_eq!(last.payload["job"], job.id.0);
    assert_eq!(last.payload["by"], "admin");
    assert_eq!(world.lanes.jobs.lock().unwrap().stopped(), [job.key]);
}

/// `yard lane stop` is a stop like `yard job stop`: it records `job.stopped`
/// with the reason and the worktree's head, and reports to flywheel.
#[test]
fn a_lane_stop_records_the_stop_and_reports_it_to_flywheel() {
    use yard::store::{PostFilter, PostKind};

    let world = World::new("lane-stop-records");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();

    world.ask(&["lane", "stop", "t-1", "--why", "wrong approach"]);

    let events = world.store.events(a).unwrap();
    let names: Vec<&str> = events.iter().map(|event| event.name.as_str()).collect();
    assert_eq!(names, ["job.stopped", "parked"]);
    assert_eq!(events[0].payload["job"], job.id.0);
    assert_eq!(events[0].payload["by"], "admin");
    assert_eq!(events[0].payload["why"], "wrong approach");
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Report),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert!(reports[0].body.contains("wrong approach"));
}

/// Identities ticket 17: yardd deletes the ref a close saved unmerged work
/// to 30 days after the close, not after the save: a save comes first and a
/// later step of the close can take days.
#[test]
fn yardd_deletes_a_closes_saved_work_30_days_after_the_close_not_the_save() {
    let mut world = World::new("saved-work");
    let a = world.ticket("a", TicketKind::Task);
    let day = |days: u64| Duration::from_secs(days * 24 * 60 * 60);
    let saved = json!({"reference": "refs/yard/closed/t-1", "commit": "abc123"});
    world.store.append_event(a, "close.saved", &saved).unwrap();

    // The close finishes on day 29.
    world.clock.advance(day(29));
    world
        .store
        .append_event(a, "after_merge.done", &json!({"unblocked": []}))
        .unwrap();
    world.store.close_ticket(a).unwrap();

    // Day 31 is 31 days after the save and 2 after the close: kept.
    world.clock.advance(day(2));
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");

    // 30 days after the close.
    world.clock.advance(day(28) + WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "close.saved_deleted");
    world.clock.advance(WAIT);
    world.tick();
    let deletions = world.store.events(a).unwrap();
    let deletions = deletions
        .iter()
        .filter(|event| event.name == "close.saved_deleted");
    assert_eq!(deletions.count(), 1);
}

#[test]
fn a_wall_clock_step_back_does_not_delay_a_waiting_ticket() {
    let mut world = World::new("step-back");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);

    // The wall clock steps back a day; then the wait passes.
    world.clock.step(Timestamp(1_000_000 - 86_400_000));
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
}

#[test]
fn a_ticket_done_in_one_pass_is_closed_and_not_launched_again() {
    let mut world = World::new("done");
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
}

#[test]
fn a_parked_ticket_is_not_relaunched_until_it_is_unparked() {
    let mut world = World::new("park");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.script(JobKind::Check, JobState::Failed, JobOutput::None);
    }

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "parked");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);

    let unparked = world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    assert_eq!(unparked.value["name"], "unparked");
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
}

/// A record after the park that is not `unparked` or `close.requested`
/// leaves it parked; a close request releases it.
#[test]
fn only_an_unpark_or_a_close_request_releases_a_park() {
    let mut world = World::new("park-release");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.script(JobKind::Check, JobState::Failed, JobOutput::None);
    }
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "parked");

    world.ask(&["ticket", "tier", "t-1", "deep", "--by", "surveyor"]);
    assert_eq!(world.last_event(a), "tier.set");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);

    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
}

/// A close requested on a ticket with an open blocker is launched: it is in
/// neither the held list nor the ready list.
#[test]
fn a_close_requested_on_a_blocked_ticket_is_launched() {
    let mut world = World::new("close-blocked");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    world.store.block(b, a).unwrap();
    world.ask(&[
        "ticket", "close", "t-2", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.last_event(b), "after_merge.done");
    world.clock.advance(WAIT);
    assert!(!world.tick().contains(&b));
}

/// A pass that errors runs again after the wait; the third error in a row
/// parks the ticket with `pass_failed`. A pass that does not error resets
/// the count.
#[test]
fn three_errors_in_a_row_park_the_ticket_and_any_other_pass_resets_the_count() {
    let mut world = World::new("errors");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world.lanes.errors.store(2, Ordering::SeqCst);
    assert_eq!(world.tick(), [a]);
    // An error is retried after the wait, not at once.
    assert_eq!(world.tick(), []);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    // The third pass waits on CI: the count starts again.
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "open_pr.done");

    world.lanes.errors.store(3, Ordering::SeqCst);
    for _ in 0..2 {
        world.clock.advance(WAIT);
        assert_eq!(world.tick(), [a]);
        assert_eq!(world.last_event(a), "open_pr.done");
    }
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    let events = world.store.events(a).unwrap();
    let parked = events.last().unwrap();
    assert_eq!(parked.name, "parked");
    assert_eq!(parked.payload["reason"], "pass_failed");
    assert_eq!(parked.payload["step"], "wait_ci");
    let seen = parked.payload["seen"].as_str().unwrap();
    assert!(seen.contains("cannot lock ref"), "{seen}");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);

    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
}

/// The question pass parks the ticket; `yard answer` records the answer as
/// a decision the next briefs carry and lets the ticket run on.
#[test]
fn an_answer_unparks_a_ticket_parked_on_questions() {
    let mut world = World::new("answer");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let questions = JobOutput::Questions {
            questions: vec!["Fade or cut?".to_string()],
            description: Default::default(),
            warning: None,
        };
        jobs.script(JobKind::Questions, JobState::Succeeded, questions);
    }
    assert_eq!(world.tick(), [a]);
    let events = world.store.events(a).unwrap();
    assert_eq!(events.last().unwrap().payload["reason"], "questions");

    let answered = world.ask(&["answer", "t-1", "--by", "surveyor", "--text", "A fade."]);
    assert_eq!(answered.text, "D-1-1 recorded; t-1 may run again");
    let decisions = world.store.decisions(a).unwrap();
    assert!(decisions[0].settled());
    let names: Vec<String> = world
        .store
        .events(a)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names[names.len() - 2..], ["questions.answered", "unparked"]);

    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
    let jobs = world.lanes.jobs.lock().unwrap();
    let build = jobs
        .started()
        .into_iter()
        .find(|spec| spec.kind == JobKind::Build);
    assert!(build.unwrap().brief.contains("- D-1-1: A fade."));
}

#[test]
fn an_answer_needs_questions_to_answer() {
    let world = World::new("no-questions");
    world.ticket("a", TicketKind::Task);
    let cli = Cli::try_parse_from([
        "yard", "--config", "c", "answer", "t-1", "--by", "s", "--text", "x",
    ])
    .unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("no unanswered questions"), "{error}"),
        Response::Ok(output) => panic!("{output:?}"),
    }
}

/// A finding held for surveyor parks the ticket; `yard settle` closes it
/// with a ruling the briefs carry, and the ticket merges.
#[test]
fn settle_closes_findings_held_for_surveyor_with_a_ruling() {
    let mut world = World::new("settle");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            )],
            notes: Vec::new(),
        };
        jobs.script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![yard::types::FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: vec![yard::types::FindingId(1)],
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        jobs.script(JobKind::Verify, JobState::Succeeded, verify);
    }
    for _ in 0..10 {
        let events = world.store.events(a).unwrap();
        if events.last().is_some_and(|last| last.name == "parked") {
            break;
        }
        world.tick();
        world.clock.advance(WAIT);
        world.pr_green_at_pushed_head();
    }
    let events = world.store.events(a).unwrap();
    assert_eq!(events.last().unwrap().payload["reason"], "surveyor");

    let settled = world.ask(&[
        "settle",
        "t-1",
        "--by",
        "surveyor",
        "1",
        "--text",
        "It refuses.",
    ]);
    assert!(
        settled.text.starts_with("D-1-1 recorded"),
        "{}",
        settled.text
    );
    assert!(
        settled.text.ends_with("t-1 may run again"),
        "{}",
        settled.text
    );
    assert_eq!(world.last_event(a), "unparked");
    assert!(world.store.decisions(a).unwrap()[0].settled());
    // Settling the last open finding releases the `surveyor` park: the next
    // tick runs the ticket with no `yard unpark`.
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn pause_stops_launching_until_resume() {
    let mut world = World::new("pause");
    let a = world.ticket("a", TicketKind::Task);

    let paused = world.ask(&["pause"]);
    assert_eq!(paused.value["paused"], true);
    assert!(
        paused.text.starts_with("launching: paused"),
        "{}",
        paused.text
    );
    assert_eq!(world.tick(), []);

    world.ask(&["resume"]);
    assert_eq!(world.tick(), [a]);
}

#[test]
fn pause_holds_its_reason_until_resume() {
    let world = World::new("pause-reason");
    let paused = world.ask(&["pause", "--reason", "box upgrade"]);
    assert_eq!(paused.value["pause_reason"], "box upgrade");
    assert!(
        paused.text.starts_with("launching: paused: box upgrade"),
        "{}",
        paused.text
    );
    let resumed = world.ask(&["resume"]);
    assert_eq!(resumed.value["pause_reason"], serde_json::Value::Null);
    let long = "x".repeat(201);
    let refused = ask_as(&world, &["pause", "--reason", &long], own(), None);
    assert!(matches!(refused, Response::Error(_)));
}

/// Settings ticket 4: a restarted `yardd` is still paused, with its reason,
/// who and since; `yard resume` clears the stored pause.
#[test]
fn a_pause_outlives_a_restart_until_resume() {
    let world = World::new("pause-restart");
    let since = world.store.now();
    world.ask(&["pause", "--by", "flywheel", "--reason", "box upgrade"]);
    world.clock.advance(Duration::from_secs(60));
    // A repeat keeps the first pause's since.
    world.ask(&["pause", "--by", "flywheel", "--reason", "box upgrade"]);

    // A restart: `yardd`'s own start-up, on a reopened store.
    let start = || {
        let store = Store::open(&world.config().database, world.clock.clone()).unwrap();
        yard::service::started(world.config(), &store, Vec::new()).unwrap()
    };
    let restarted = start();
    {
        let state = restarted.lock();
        assert!(state.paused);
        assert_eq!(state.pause_reason.as_deref(), Some("box upgrade"));
        assert_eq!(state.paused_by.as_deref(), Some("flywheel"));
        assert_eq!(state.paused_since, Some(since));
    }

    // `yard resume`, sent to the restarted service.
    let cli =
        Cli::try_parse_from(["yard", "--config", "c", "resume", "--why", "upgrade done"]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    let server = Server {
        shared: restarted,
        ..world.server()
    };
    assert!(matches!(server.answer(&request), Response::Ok(_)));

    let again = start();
    let state = again.lock();
    assert!(!state.paused);
    assert_eq!(state.paused_by, None);
    assert_eq!(state.pause_reason, None);
    assert_eq!(state.paused_since, None);
}

/// A pause or resume whose stored change fails writes no post and leaves
/// launching as it was: the post and the stored pause commit together.
#[test]
fn a_cli_pause_and_resume_write_their_post_and_the_stored_pause_together() {
    let world = World::new("pause-atomic");
    let posts = || {
        world
            .store
            .posts_since(Timestamp(0))
            .unwrap()
            .into_iter()
            .filter(|post| post.kind == yard::store::PostKind::Action)
            .count()
    };
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    db.execute_batch("ALTER TABLE pause RENAME TO pause_away")
        .unwrap();
    let cli = |args: &[&str]| {
        let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
        Request {
            command: cli.command,
            stdin: String::new(),
            token: None,
        }
    };
    let refused = world.server().answer(&cli(&["pause", "--by", "flywheel"]));
    assert!(matches!(refused, Response::Error(_)));
    assert_eq!(posts(), 0);
    assert!(!world.shared.lock().paused);

    db.execute_batch("ALTER TABLE pause_away RENAME TO pause")
        .unwrap();
    world.ask(&["pause", "--by", "flywheel"]);
    assert_eq!(posts(), 1);
    db.execute_batch("ALTER TABLE pause RENAME TO pause_away")
        .unwrap();
    let refused = world
        .server()
        .answer(&cli(&["resume", "--why", "the box is back"]));
    assert!(matches!(refused, Response::Error(_)));
    assert_eq!(posts(), 1);
    assert!(world.shared.lock().paused);
}

#[test]
fn a_cli_pause_reports_its_by_or_admin_as_who_paused() {
    let world = World::new("pause-by");
    world.ask(&["pause", "--by", "flywheel"]);
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("flywheel"));
    world.ask(&["resume", "--why", "the box is back"]);
    assert_eq!(world.shared.lock().paused_by, None);
    world.ask(&["pause"]);
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("admin"));
}

#[test]
fn a_cli_pause_writes_an_action_post_from_its_actor_and_a_repeat_writes_none() {
    let world = World::new("pause-post");
    let store = &world.store;
    let lines = || -> Vec<(String, String)> {
        let mut posts = store.posts_since(yard::types::Timestamp(0)).unwrap();
        posts.retain(|post| post.kind == yard::store::PostKind::Action);
        posts.into_iter().map(|p| (p.sender, p.body)).collect()
    };
    world.ask(&["pause", "--by", "flywheel", "--reason", "maintenance"]);
    world.ask(&["pause", "--by", "flywheel", "--reason", "maintenance"]);
    assert_eq!(
        lines(),
        [(
            "flywheel".to_string(),
            "Paused launching: maintenance".to_string()
        )]
    );
    // Another actor does not take the pause over: it is refused, writes no
    // post and leaves the pause flywheel's.
    let cli =
        Cli::try_parse_from(["yard", "--config", "c", "pause", "--reason", "maintenance"]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    let response = world.server().answer(&request);
    assert!(
        matches!(&response, Response::Error(error) if error.contains("already paused by flywheel")),
        "{response:?}"
    );
    assert_eq!(lines().len(), 1);
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("flywheel"));
}

/// Show `ticket`'s PR at its last pushed commit, its checks passed.
fn pr_green(world: &World, ticket: TicketId) {
    let events = world.store.events(ticket).unwrap();
    let last = |name: &str, key: &str| {
        let event = events.iter().rev().find(|event| event.name == name);
        event.map(|event| event.payload[key].clone()).unwrap()
    };
    let pr = yard::types::PrNumber(last("open_pr.done", "pr").as_i64().unwrap());
    let head = yard::types::CommitSha(last("push.done", "commit").as_str().unwrap().to_string());
    let passed = FakeGitHub::snapshot(&head, CheckState::Passed);
    world
        .lanes
        .github
        .lock()
        .unwrap()
        .set_pr(pr, passed)
        .unwrap();
}

/// The tickets holding `main:example/widgets`, when it is open.
fn main_holders(world: &World) -> Option<Vec<TicketId>> {
    let open = world.store.open_conditions().unwrap();
    let main = open.into_iter().find(|c| c.name == "main:example/widgets");
    main.map(|condition| condition.tickets)
}

/// Order O6 (`docs/design/order.md`, section 4): a red main holds merges
/// only.
#[test]
fn a_red_main_holds_merges_and_new_work_starts_builds_and_waits_at_its_merge() {
    let mut world = World::new("red");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);

    world.lanes.green.store(false, Ordering::SeqCst);
    world.clock.advance(WAIT);
    pr_green(&world, a);
    // The ticket in flight waits at the merge. The passes share one fake
    // git head, so b starts in a tick of its own, after a's pass is over, and
    // does not depend on which thread runs first.
    assert_eq!(world.tick(), [a]);
    let b = world.ticket("b", TicketKind::Task);
    assert_eq!(world.tick(), [b]);
    assert_eq!(
        world.ask(&["status"]).value["red"],
        json!(["example/widgets"])
    );
    assert!(
        world
            .ask(&["status"])
            .text
            .contains("red main, merges held: example/widgets"),
        "{}",
        world.ask(&["status"]).text
    );
    assert_eq!(world.last_event(a), "review.done");
    assert!(
        world
            .store
            .events(b)
            .unwrap()
            .iter()
            .any(|e| e.name == "push.done")
    );
    // A start holds no `main:<repo>`: only the held merge does.
    assert_eq!(main_holders(&world), Some(vec![a]));

    pr_green(&world, b);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(b), "review.done");
    assert_eq!(main_holders(&world), Some(vec![a, b]));

    world.lanes.green.store(true, Ordering::SeqCst);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.last_event(b), "after_merge.done");
    assert_eq!(main_holders(&world), None);
}

/// Order O3 (`docs/design/order.md`, section 4): mark `ticket` as the fix
/// for its repo's red main.
fn mark_fixes_main(world: &World, ticket: TicketId, why: &str) {
    let ticket = ticket.to_string();
    let args = [
        "ticket",
        "fixes-main",
        &ticket,
        "--by",
        "surveyor",
        "--why",
        why,
    ];
    world.ask(&args);
}

/// The `main.hold_passed` steps recorded on `ticket`, oldest first.
fn hold_passed(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .filter(|event| event.name == "main.hold_passed")
        .map(|event| event.payload["step"].as_str().unwrap().to_string())
        .collect()
}

/// The bodies of `yardd`'s reports to the owner.
fn reports(world: &World) -> Vec<String> {
    let mut posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts.retain(|post| post.kind == yard::store::PostKind::Report && post.sender == "yardd");
    posts.into_iter().map(|post| post.body).collect()
}

#[test]
fn on_a_red_main_a_marked_ticket_merges_and_an_unmarked_urgent_one_starts_and_waits_at_its_merge() {
    let mut world = World::with("fixes-main", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.pending_ci();
    // In flight before main turns red: it waits at its merge.
    let flying = world.ticket("in flight", TicketKind::Task);
    set_priority(&world, flying, "urgent", Some("checks fail on it"));
    assert_eq!(world.tick(), [flying]);

    world.lanes.green.store(false, Ordering::SeqCst);
    let urgent = world.ticket("urgent", TicketKind::Task);
    set_priority(&world, urgent, "urgent", Some("a reviewer is broken"));
    pr_green(&world, flying);
    world.clock.advance(WAIT);
    // The unmarked urgent ticket starts on the red main and builds.
    assert_eq!(world.tick(), [flying, urgent]);
    assert_eq!(world.last_event(flying), "review.done");
    pr_green(&world, urgent);
    world.clock.advance(WAIT);
    world.tick();
    // Its checks pass and it waits at its merge.
    assert_eq!(world.last_event(urgent), "review.done");

    // The marked ticket starts, and its merge goes through the hold.
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&fix));
    // Nothing passed the hold yet, so nothing is recorded or reported.
    assert!(hold_passed(&world, fix).is_empty());
    assert!(reports(&world).is_empty());
    pr_green(&world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(world.last_event(urgent), "review.done");
    assert_eq!(world.last_event(flying), "review.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
    assert_eq!(
        reports(&world),
        [format!(
            "{fix} merged while main is red, as its fix (marked by surveyor: test x fails on main)"
        )]
    );
    // The mark is gone once the ticket closes.
    let closed = world.store.ticket(fix).unwrap();
    assert_eq!(closed.state, yard::store::TicketState::Closed);
    assert!(!closed.fixes_main);

    world.lanes.green.store(true, Ordering::SeqCst);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(flying), "after_merge.done");
    assert_eq!(world.last_event(urgent), "after_merge.done");
}

/// A world whose repo sets `red_main_holds_merges = false` (order.md,
/// Amendment 2026-12-12).
fn unheld_world(name: &str) -> World {
    World::with(name, |text| {
        let off = text
            .replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
            .replacen(
                "main_checks = [\"ci\"]\n",
                "main_checks = [\"ci\"]\nred_main_holds_merges = false\n",
                1,
            );
        assert!(off.contains("red_main_holds_merges = false\n"));
        off
    })
}

/// Order O10: with `red_main_holds_merges = false` a red main holds no
/// merge, and is red still: its alert fires and a head failing only what
/// fails on main waits `main_red` with no fix round.
#[test]
fn with_red_main_holding_no_merges_a_green_head_merges_and_one_failing_mains_checks_waits() {
    let mut world = unheld_world("red-unheld");
    world.pending_ci();
    let green = world.ticket("green", TicketKind::Task);
    assert_eq!(world.tick(), [green]);

    // Main turns red on `ci`, for the dispatcher and for the conductor.
    world.lanes.green.store(false, Ordering::SeqCst);
    world
        .lanes
        .github
        .lock()
        .unwrap()
        .set_main_red("m-red", &["ci"]);
    let failing = world.ticket("failing", TicketKind::Task);
    pr_green(&world, green);
    world.clock.advance(WAIT);
    // The green head merges through the red main, unmarked and unrecorded.
    assert_eq!(world.tick(), [green, failing]);
    assert_eq!(world.last_event(green), "after_merge.done");
    assert!(hold_passed(&world, green).is_empty());
    assert!(reports(&world).is_empty());
    // Main is red still, and says merges are not held.
    let status = world.ask(&["status"]);
    assert_eq!(status.value["red"], json!(["example/widgets"]));
    assert_eq!(
        status.value["red_merges_not_held"],
        json!(["example/widgets"])
    );
    assert!(
        status.text.contains("red main, merges held: none")
            && status
                .text
                .contains("repo example/widgets:\n  main: red, merges not held"),
        "{}",
        status.text
    );
    // A head failing only `ci`, which fails on main, waits `main_red`: no
    // rerun and no fix round.
    let head = world
        .lanes
        .git
        .lock()
        .unwrap()
        .pushed()
        .last()
        .cloned()
        .unwrap();
    let failed = FakeGitHub::snapshot(&head, CheckState::Failed);
    world
        .lanes
        .github
        .lock()
        .unwrap()
        .set_pr(yard::types::PrNumber(2), failed)
        .unwrap();
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(waits_with(&world, failing).0, "main_red");
    assert!(world.lanes.github.lock().unwrap().reruns().is_empty());
    let jobs = world.lanes.jobs.lock().unwrap().started();
    assert!(
        !jobs.iter().any(|spec| spec.kind == JobKind::Fix),
        "{jobs:?}"
    );
    // The waiting head holds `main:<repo>`, whose alert fires as for any
    // red main.
    assert_eq!(main_holders(&world), Some(vec![failing]));
    world.clock.advance(Duration::from_secs(31 * 60));
    world.tick();
    let alerts = to_flywheel(&world, yard::store::PostKind::Alert);
    assert!(
        alerts
            .iter()
            .any(|alert| alert.body.contains("Main of example/widgets has been red")),
        "{alerts:?}"
    );
}

/// Order O10: with `red_main_holds_merges = false` a fix for red main still
/// sorts first while main is red.
#[test]
fn a_red_main_that_holds_no_merges_still_sorts_its_fix_first() {
    let mut world = unheld_world("red-unheld-order");
    world.pending_ci();
    let urgent = world.ticket("urgent", TicketKind::Task);
    set_priority(&world, urgent, "urgent", Some("set first"));
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "ci fails on main");
    world.lanes.green.store(false, Ordering::SeqCst);
    world.store.record_main("example/widgets", true).unwrap();
    let ordered = world.store.ready_ordered().unwrap();
    let ids: Vec<TicketId> = ordered.iter().map(|(ticket, _)| ticket.id).collect();
    assert_eq!(ids, [fix, urgent]);
    assert_eq!(world.tick()[0], fix);
}

/// Hold `ticket`'s merge, by flywheel, for `why`.
fn merge_hold(world: &World, ticket: TicketId, why: &str) -> Output {
    let ticket = ticket.to_string();
    let args = [
        "ticket",
        "hold",
        &ticket,
        "--merge-only",
        "--why",
        why,
        "--by",
        "flywheel",
    ];
    world.ask(&args)
}

/// move.md section 3, Merge holds: a merge-held ticket runs every step up to
/// its merge and waits there, keeping its lane, unparked; only
/// `--merge-only --clear` releases it, and the next pass merges it.
#[test]
fn a_merge_held_ticket_reaches_its_merge_and_waits_until_the_hold_is_cleared() {
    let mut world = World::new("merge-hold");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    // Set on a running ticket: it stops nothing that runs.
    let shown = merge_hold(&world, a, "wait for a measured week");
    assert_eq!(shown.value["merge_hold"]["by"], "flywheel");
    assert_eq!(shown.value["merge_hold"]["why"], "wait for a measured week");
    assert!(shown.notes.is_empty(), "{:?}", shown.notes);

    pr_green(&world, a);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    // Every step up to the merge ran; the merge waits, with the hold as why.
    assert_eq!(world.last_event(a), "review.done");
    let waiting = world.store.open_wait(a).unwrap().unwrap();
    assert_eq!(waiting.reason, "merge");
    assert_eq!(waiting.cause.as_deref(), Some("merge_hold"));
    assert_eq!(
        waiting.detail.as_deref(),
        Some("held by flywheel: wait for a measured week")
    );
    assert!(world.store.parks().unwrap().is_empty());
    let status = world.ask(&["status"]);
    assert_eq!(status.value["merge_held"][0]["ticket"], json!(a));
    assert_eq!(status.value["merge_held_lanes"], 1);
    assert!(
        status
            .text
            .contains(&format!("merge held: {a} (1 lanes held by merge holds)")),
        "{}",
        status.text
    );
    assert_eq!(status.value["parked"], json!([]));

    // A later pass still waits; a plain --clear leaves the merge hold.
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "review.done");
    world.ask(&["ticket", "hold", &a.to_string(), "--clear"]);
    assert!(world.store.merge_hold(a).unwrap().is_some());
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "review.done");

    let cleared = world.ask(&[
        "ticket",
        "hold",
        &a.to_string(),
        "--merge-only",
        "--clear",
        "--by",
        "flywheel",
    ]);
    assert_eq!(cleared.value["merge_hold"], json!(null));
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    let events = world.store.events(a).unwrap();
    let holds: Vec<_> = events
        .iter()
        .filter(|event| event.name == "ticket.merge_hold")
        .map(|event| event.payload.clone())
        .collect();
    assert_eq!(
        holds,
        [
            json!({"by": "flywheel", "set": true, "why": "wait for a measured week"}),
            json!({"by": "flywheel", "set": false, "why": null}),
        ]
    );
}

/// A parked ticket keeps its claim and takes no lane, so a merge hold set on
/// it is listed and holds no lane.
#[test]
fn a_merge_hold_on_a_parked_ticket_holds_no_lane() {
    let mut world = World::new("merge-hold-parked");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.script(JobKind::Check, JobState::Failed, JobOutput::None);
    }
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "parked");
    merge_hold(&world, a, "wait for a measured week");

    let status = world.ask(&["status"]);
    assert_eq!(status.value["parked"], json!([a]));
    assert_eq!(status.value["merge_held"][0]["ticket"], json!(a));
    assert_eq!(status.value["merge_held_lanes"], 0);
    assert!(
        status
            .text
            .contains(&format!("merge held: {a} (0 lanes held by merge holds)")),
        "{}",
        status.text
    );
}

/// move.md section 3: the merge hold wins over the `fixes_main` pass through
/// a red main, and is the reason the ticket shows.
#[test]
fn a_merge_held_fix_does_not_merge_through_a_red_main() {
    let mut world = World::new("merge-hold-fix");
    world.pending_ci();
    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    let shown = merge_hold(&world, fix, "measure first");
    assert_eq!(shown.notes.len(), 1, "{:?}", shown.notes);
    assert!(shown.notes[0].contains("a red main stays red"));
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&fix));
    pr_green(&world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "review.done");
    assert!(hold_passed(&world, fix).is_empty());
    let waiting = world.store.open_wait(fix).unwrap().unwrap();
    assert_eq!(waiting.cause.as_deref(), Some("merge_hold"));
}

/// A plain hold still keeps a ticket from running at all.
#[test]
fn a_start_hold_still_keeps_a_ticket_from_running() {
    let mut world = World::new("start-hold");
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "hold", &a.to_string(), "--until", "2099-01-01"]);
    assert!(world.tick().is_empty());
    assert!(world.store.events(a).unwrap().is_empty());
}

#[test]
fn a_marked_ticket_starts_over_a_full_cap_under_the_hosts_capacity_and_merges_while_red() {
    // The host may run three; a role set two, and both are taken.
    let mut world = World::with("fixes-cap", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);

    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    let second = world.ticket("second fix", TicketKind::Task);
    let other = world.ticket("other", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(Duration::from_secs(1));
    mark_fixes_main(&world, second, "test x fails on main");
    world.clock.advance(WAIT);
    // The first marked ticket takes a third lane; the second marked one
    // and the unmarked one wait for the cap.
    let launched = world.tick();
    assert!(launched.contains(&fix), "{launched:?}");
    assert!(
        !launched.contains(&second) && !launched.contains(&other),
        "{launched:?}"
    );

    pr_green(&world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
}

/// Record that `ticket` parked `workflow_edit`, and that an unpark released
/// it, with the role's push recorded between the two when `pushed`.
fn release_workflow_edit(world: &World, ticket: TicketId, pushed: bool) {
    let store = &world.store;
    let held = json!({"branch": "b", "commit": "c1", "paths": [], "remote": null});
    store.append_event(ticket, "push.held", &held).unwrap();
    let reason = "workflow_edit";
    let parked = json!({"step": "push", "reason": reason, "seen": "", "logs": []});
    store.append_event(ticket, "parked", &parked).unwrap();
    if pushed {
        let done = json!({"commit": "c1", "node": "publish", "outcome": "done"});
        store.append_event(ticket, "push.done", &done).unwrap();
    }
    store
        .append_event(ticket, "unparked", &json!({"by": "coordinator"}))
        .unwrap();
}

/// t-293: an unpark of a `workflow_edit` park, with the head on the remote,
/// opens the PR on the next tick even while the host's lanes are taken by
/// the cap a role set. The host's `capacity` still bounds it, and an unpark
/// with no push recorded waits for a lane as any unparked ticket does.
#[test]
fn an_unparked_workflow_edit_with_its_head_pushed_starts_over_a_full_cap_under_capacity() {
    let mut world = World::with("workflow-cap", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);

    let bare = world.ticket("bare", TicketKind::Task);
    release_workflow_edit(&world, bare, false);
    let pushed = world.ticket("pushed", TicketKind::Task);
    release_workflow_edit(&world, pushed, true);
    world.clock.advance(WAIT);
    let launched = world.tick();
    assert!(launched.contains(&pushed), "{launched:?}");
    assert!(!launched.contains(&bare), "{launched:?}");
}

#[test]
fn a_marked_ticket_goes_to_the_host_it_may_start_on_over_the_cap_not_the_first_full_one() {
    // Both hosts are at the cap a role set. `lane-host`, first in the
    // config, is at its capacity too; `far-host`'s worker allows three.
    let mut world = two_hosts("fixes-placement", |text| text);
    let _far = fake_worker_with_lanes(&world.shared, "far-host", &["example/widgets"], Some(3));
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));

    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    let launched = world.tick();
    assert!(launched.contains(&fix), "{launched:?}");
    assert_eq!(placed_on(&world, fix).as_deref(), Some("far-host"));
}

#[test]
fn a_fix_marked_after_another_keeps_holding_main_while_its_merge_waits_behind_it() {
    let mut world = World::with("fixes-held", |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
    });
    world.pending_ci();
    world.lanes.green.store(false, Ordering::SeqCst);
    let first = world.ticket("first fix", TicketKind::Task);
    mark_fixes_main(&world, first, "test x fails on main");
    assert_eq!(world.tick(), [first]);
    world.clock.advance(Duration::from_secs(1));
    let second = world.ticket("second fix", TicketKind::Task);
    mark_fixes_main(&world, second, "test y fails on main");
    assert_eq!(world.tick(), [second]);
    // Its checks pass; the earlier mark is open, so its merge is held.
    pr_green(&world, second);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(main_holders(&world), Some(vec![second]));
    // A tick that runs no pass over it does not let it go.
    world.tick();
    assert_eq!(main_holders(&world), Some(vec![second]));
}

#[test]
fn a_marked_ticket_waits_for_a_lane_on_a_host_at_its_capacity() {
    // The cap is the host's whole capacity, and it is taken.
    let mut world = World::new("fixes-capacity");
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);

    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    assert!(!world.tick().contains(&fix));
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&fix));
}

#[test]
fn a_merge_first_under_the_mark_is_reported_as_merged() {
    let mut world = World::new("fixes-merge");
    world.pending_ci();
    let fix = world.ticket("fix", TicketKind::Task);
    assert_eq!(world.tick(), [fix]);
    world.lanes.green.store(false, Ordering::SeqCst);
    mark_fixes_main(&world, fix, "the base is broken");
    world.pr_green_at_pushed_head();
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [fix]);
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
    assert_eq!(
        reports(&world),
        [format!(
            "{fix} merged while main is red, as its fix (marked by surveyor: the base is broken)"
        )]
    );
}

/// Make every write of a `main.hold_passed` record fail, as a busy database
/// does, or let them through again.
fn fail_hold_records(world: &World, fail: bool) {
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    let sql = match fail {
        true => {
            "CREATE TRIGGER no_hold_passed BEFORE INSERT ON events
             WHEN NEW.name = 'main.hold_passed'
             BEGIN SELECT RAISE(ABORT, 'database is busy'); END;"
        }
        false => "DROP TRIGGER no_hold_passed;",
    };
    db.execute_batch(sql).unwrap();
}

#[test]
fn a_merge_whose_record_cannot_be_written_is_held_not_made_unrecorded() {
    let mut world = World::new("fixes-merge-record");
    world.pending_ci();
    let fix = world.ticket("fix", TicketKind::Task);
    assert_eq!(world.tick(), [fix]);
    world.lanes.green.store(false, Ordering::SeqCst);
    mark_fixes_main(&world, fix, "the base is broken");
    world.pr_green_at_pushed_head();
    fail_hold_records(&world, true);
    world.clock.advance(WAIT);
    world.tick();
    // GitHub was not asked to merge, and the owner was told nothing.
    assert_ne!(world.last_event(fix), "after_merge.done");
    assert!(hold_passed(&world, fix).is_empty());
    assert!(reports(&world).is_empty());

    fail_hold_records(&world, false);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    assert_eq!(hold_passed(&world, fix), ["merge"]);
    assert_eq!(reports(&world).len(), 1);
}

#[test]
fn a_marked_ticket_is_urgent_first_only_while_main_is_red() {
    let mut world = World::new("fixes-order");
    world.pending_ci();
    let ready = |world: &World| -> Vec<(TicketId, String)> {
        let ordered = world.store.ready_ordered().unwrap();
        ordered
            .into_iter()
            .map(|(ticket, effective)| (ticket.id, effective.level.to_string()))
            .collect()
    };
    let [old, urgent, fix, later] =
        ["old", "urgent", "fix", "later"].map(|title| world.ticket(title, TicketKind::Task));
    let blocker = world.ticket("blocker", TicketKind::Task);
    world.store.block(old, blocker).unwrap();
    set_priority(&world, urgent, "urgent", Some("set first"));
    world.clock.advance(Duration::from_secs(1));
    mark_fixes_main(&world, later, "marked first");
    world.clock.advance(Duration::from_secs(1));
    mark_fixes_main(&world, fix, "marked second");
    world.store.block(fix, blocker).unwrap();
    world.store.unblock(old, blocker).unwrap();

    // Green: the mark adds nothing.
    let normal = |id| (id, "normal".to_string());
    assert_eq!(
        ready(&world),
        [
            (urgent, "urgent".to_string()),
            normal(old),
            normal(later),
            normal(blocker)
        ]
    );

    // Red: the marked tickets lead, by the time each was marked, ahead of
    // the older urgent one; the blocker of a marked ticket inherits urgent.
    world.store.record_main("example/widgets", true).unwrap();
    let first = |id| (id, "urgent".to_string());
    assert_eq!(
        ready(&world),
        [first(later), first(urgent), first(blocker), normal(old)]
    );
    let effective = world.store.effective_priority(blocker).unwrap();
    assert_eq!(effective.from, Some(fix));

    // Green again: back to its own level.
    world.store.record_main("example/widgets", false).unwrap();
    assert_eq!(ready(&world)[0], first(urgent));

    // Paused, a marked ticket does not start on a red main.
    world.lanes.green.store(false, Ordering::SeqCst);
    world.ask(&["pause"]);
    assert_eq!(world.tick(), []);
    world.ask(&["resume"]);
    // The marked ticket leads; the one marked behind a blocker is held as
    // any other ticket.
    let launched = world.tick();
    assert_eq!(launched[0], later);
    assert!(!launched.contains(&fix), "{launched:?}");
}

/// Order O1 (`docs/design/order.md`, section 3).
fn set_priority(world: &World, ticket: TicketId, level: &str, why: Option<&str>) {
    let ticket = ticket.to_string();
    let mut args = vec!["ticket", "priority", &ticket, level, "--by", "surveyor"];
    if let Some(why) = why {
        args.extend(["--why", why]);
    }
    world.ask(&args);
}

#[test]
fn an_urgent_ticket_with_a_higher_id_starts_first() {
    let mut world = World::new("urgent-first");
    world.pending_ci();
    let [a, _b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    set_priority(&world, c, "urgent", Some("checks fail on it"));
    assert_eq!(world.tick(), [c, a]);
}

#[test]
fn of_two_urgent_tickets_the_one_marked_first_starts_first() {
    let mut world = World::new("urgent-time");
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    set_priority(&world, c, "urgent", Some("marked first"));
    world.clock.advance(Duration::from_secs(1));
    set_priority(&world, b, "urgent", Some("marked second"));
    assert_eq!(world.tick(), [c, b]);
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&a));
}

#[test]
fn a_normal_ticket_blocking_an_urgent_one_starts_before_an_older_normal_one() {
    let world = World::new("urgent-inherit");
    let [old, blocker] = ["old", "blocker"].map(|title| world.ticket(title, TicketKind::Task));
    let target = world
        .store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "target".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: vec![blocker],
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    set_priority(&world, target, "urgent", Some("main is failing"));
    let ready: Vec<TicketId> = world
        .store
        .ready_list()
        .unwrap()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ready, [blocker, old]);

    // Once the urgent ticket closes, the blocker sorts as normal: by id.
    world.store.close_ticket(target).unwrap();
    let ready: Vec<TicketId> = world
        .store
        .ready_list()
        .unwrap()
        .iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(ready, [old, blocker]);
}

#[test]
fn a_blocker_of_an_urgent_ticket_takes_the_only_lane_before_an_older_ticket() {
    let mut world = World::with("urgent-lane", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1)
    });
    world.pending_ci();
    let [old, blocker] = ["old", "blocker"].map(|title| world.ticket(title, TicketKind::Task));
    let target = world.ticket("target", TicketKind::Task);
    world.store.block(target, blocker).unwrap();
    set_priority(&world, target, "urgent", Some("main is failing"));
    assert_eq!(world.tick(), [blocker]);
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&old));
}

#[test]
fn with_one_lane_the_ticket_in_the_earlier_milestone_starts_whatever_the_ids() {
    let mut world = World::with("milestone-lane", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1).replacen(
            "ci_start_minutes = 15\n",
            "ci_start_minutes = 15\nmilestones = [\"v1\", \"v2\"]\n",
            1,
        )
    });
    world.pending_ci();
    let later = world.ticket("later", TicketKind::Task);
    let earlier = world.ticket("earlier", TicketKind::Task);
    world.store.set_milestone(later, Some("v2")).unwrap();
    world.store.set_milestone(earlier, Some("v1")).unwrap();
    assert_eq!(world.tick(), [earlier]);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&later)
    );
}

/// D-451-1: with one lane, a `low` ticket in an earlier milestone starts
/// before a `normal` one in a later (milestone rank comes before priority).
#[test]
fn with_one_lane_a_low_ticket_in_an_earlier_milestone_starts_before_a_normal_one_in_a_later() {
    let mut world = World::with("milestone-low", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1)
    });
    world.pending_ci();
    let normal_later = world.ticket("normal later", TicketKind::Task);
    let low_earlier = world.ticket("low earlier", TicketKind::Task);
    // v1 is named first, so it ranks first.
    world.store.set_milestone(low_earlier, Some("v1")).unwrap();
    world.store.set_milestone(normal_later, Some("v2")).unwrap();
    set_priority(&world, low_earlier, "low", None);
    assert_eq!(world.tick(), [low_earlier]);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&normal_later)
    );
}

/// D-451-1: an urgent ticket in a later milestone starts before a normal
/// one in an earlier; a new rank is read at the next tick and stops no
/// running ticket.
#[test]
fn urgent_goes_before_the_milestone_and_a_new_rank_applies_at_the_next_tick() {
    let mut world = World::with("milestone-rank", |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1)
    });
    world.pending_ci();
    let earlier = world.ticket("earlier", TicketKind::Task);
    let urgent = world.ticket("urgent", TicketKind::Task);
    let later = world.ticket("later", TicketKind::Task);
    world.store.set_milestone(earlier, Some("v1")).unwrap();
    world.store.set_milestone(urgent, Some("v2")).unwrap();
    world.store.set_milestone(later, Some("v2")).unwrap();
    set_priority(&world, urgent, "urgent", Some("a user is down"));
    assert_eq!(world.tick(), [urgent]);
    world
        .store
        .rank_milestone(None, "v2", 1, "surveyor", "v2 ships first")
        .unwrap();
    // The running ticket keeps its lane.
    assert_eq!(world.tick(), []);
    assert!(
        world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&urgent)
    );
    park(&world, urgent, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [later]);
}

#[test]
fn a_low_ticket_starts_only_when_no_other_ticket_of_its_repo_is_ready() {
    // One lane: the normal ticket, which sorts first, takes it.
    let mut world = World::with("low", |text| text.replacen("lanes = 2\n", "lanes = 1\n", 1));
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let normal = world.ticket("normal", TicketKind::Task);
    set_priority(&world, low, "low", None);
    assert_eq!(world.tick(), [normal]);
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&low));
}

#[test]
fn a_low_ticket_takes_a_lane_the_started_normal_ticket_left_free() {
    let mut world = World::new("low-spare");
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let normal = world.ticket("normal", TicketKind::Task);
    set_priority(&world, low, "low", None);
    // Two lanes: the normal ticket started and holds nothing back.
    assert_eq!(world.tick(), [normal, low]);
}

#[test]
fn a_ready_ticket_no_host_can_take_does_not_keep_the_next_from_starting() {
    let mut world = World::new("unplaceable");
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let stuck = world.ticket("stuck", TicketKind::Task);
    let next = world.ticket("next", TicketKind::Task);
    set_priority(&world, low, "low", None);
    set_priority(&world, stuck, "urgent", Some("checks fail on it"));
    // Placed by an earlier pass on a host that has left `[hosts]`.
    let payload = json!({"host": "gone-host"});
    world.store.append_event(stuck, "placed", &payload).unwrap();
    assert_eq!(world.tick(), [next, low]);
    // Nor a low one: it is held back only by a ticket that could start.
    let mut world = World::with("unplaceable-low", |text| {
        text.replacen("lanes = 2\n", "lanes = 3\n", 1)
    });
    world.pending_ci();
    let low = world.ticket("low", TicketKind::Task);
    let stuck = world.ticket("stuck", TicketKind::Task);
    set_priority(&world, low, "low", None);
    world.store.append_event(stuck, "placed", &payload).unwrap();
    assert_eq!(world.tick(), [low]);
}

#[test]
fn a_running_ticket_is_not_stopped_when_an_urgent_one_becomes_ready() {
    let mut world = World::new("urgent-running");
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    let fix = world.ticket("fix", TicketKind::Task);
    set_priority(&world, fix, "urgent", Some("checks fail on it"));
    world.clock.advance(WAIT);
    // Both keep their lanes and run again; the urgent ticket waits for one.
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert!(
        world
            .store
            .events(a)
            .unwrap()
            .iter()
            .all(|e| e.name != "job.stopped")
    );
}

#[test]
fn a_sweep_keeps_its_repo_to_itself() {
    let mut world = World::new("sweep");
    world.pending_ci();
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    let task = world.ticket("task", TicketKind::Task);
    assert_eq!(world.tick(), [sweep]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [sweep]);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&task)
    );
}

#[test]
fn a_sweep_does_not_start_beside_a_lane_in_its_repo() {
    let mut world = World::new("sweep-after");
    world.pending_ci();
    let task = world.ticket("task", TicketKind::Task);
    assert_eq!(world.tick(), [task]);
    let sweep = world.ticket("sweep", TicketKind::Sweep);
    // The task waits on its CI and keeps its lane: the sweep does not start.
    assert_eq!(world.tick(), []);
    assert!(
        !world
            .store
            .held_by("run@lane-host")
            .unwrap()
            .contains(&sweep)
    );
}

/// The brake stops a ticket past this many times the median: the default,
/// which the tests' configs keep (read from it, so a change to it does not
/// break these tests).
const SPEND_FACTOR: u32 = yard::config::Limits::DEFAULT.spend_factor;
const FACTOR: f64 = SPEND_FACTOR as f64;

#[test]
fn the_spend_brake_stops_a_ticket_past_spend_factor_times_the_median() {
    let mut world = World::new("brake");
    let spent = |id: TicketId, tokens: u64, cost_usd: f64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job_using(
                job.id,
                JobState::Succeeded,
                "log",
                Some(tokens),
                &paid(cost_usd),
            )
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 100, 1.0);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, 100, FACTOR + 0.5);
    // Exactly `FACTOR` times the median is not past it: this one launches.
    let boundary = world.ticket("boundary", TicketKind::Task);
    spent(boundary, 100, FACTOR);

    assert_eq!(world.tick(), [boundary]);
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(
        stop.payload,
        json!({
            "measure": "cost", "tokens": 100, "median_tokens": 100, "cost_usd": FACTOR + 0.5,
            "median_cost_usd": 1.0, "median_of": "tier", "median_tier": "normal",
            "median_sample": 3, "estimated_share": 0.0, "estimated_jobs": 0,
            "jobs_at_zero": 0, "for": "flywheel", "factor": SPEND_FACTOR
        })
    );

    // Once unparked, the brake lets it run.
    world.ask(&["unpark", "t-4", "--by", "flywheel"]);
    assert_eq!(world.tick(), [costly]);
}

/// A stored `limits.spend_factor` of 2 is the brake's factor at admission:
/// a ticket at 2.5 times the median stops, though the default 8 lets it
/// run, and `spend.stopped` records the 2.
#[test]
fn a_set_spend_factor_is_the_brakes_factor_and_the_stop_records_it() {
    let mut world = World::new("brake-set-factor");
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent_on(
            &world.store,
            merged,
            JobKind::Build,
            Some(Tier::Normal),
            Some(1.0),
        );
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    let costly = world.ticket("costly", TicketKind::Task);
    spent_on(
        &world.store,
        costly,
        JobKind::Build,
        Some(Tier::Normal),
        Some(2.5),
    );
    world.ask(&["set", "limits.spend_factor", "2", "--why", "brake sooner"]);

    assert_eq!(world.tick(), Vec::<TicketId>::new());
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["factor"], 2);
    assert_ne!(2, SPEND_FACTOR, "the default would have let it run");
}

/// A started job of `kind` on `id` that cost `cost_usd`, picked under
/// `tier` when one is given.
fn spent_on(store: &Store, id: TicketId, kind: JobKind, tier: Option<Tier>, cost_usd: Option<f64>) {
    let run = store.start_run(id, "lane-host").unwrap();
    let job = store.new_job(run, id, kind).unwrap();
    if let Some(tier) = tier {
        let model = JobModel::of("example/large", "example");
        store.set_job_model(job.id, &model, tier).unwrap();
    }
    store.set_job_handle(job.id, "job").unwrap();
    let usage = cost_usd.map(paid).unwrap_or_default();
    store
        .finish_job_using(job.id, JobState::Succeeded, "log", Some(100), &usage)
        .unwrap();
    store.end_run(run, "done").unwrap();
}

/// Three merged tickets of one normal-tier build job at $1 each: a median
/// of $1.
fn merged_at_a_dollar(world: &World) {
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent_on(
            &world.store,
            merged,
            JobKind::Build,
            Some(Tier::Normal),
            Some(1.0),
        );
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
}

fn braked(world: &World, ticket: TicketId) -> Option<serde_json::Value> {
    let mut medians = yard::dispatcher::Medians::new();
    let stopped =
        yard::dispatcher::brake(&world.store, ticket, &mut medians, SPEND_FACTOR).unwrap();
    let events = world.store.events(ticket).unwrap();
    let stop = events
        .into_iter()
        .find(|event| event.name == "spend.stopped");
    assert_eq!(stopped, stop.is_some());
    stop.map(|stop| stop.payload)
}

/// A ticket set to `tier` with one build job that cost `cost_usd`.
fn ticket_at(world: &World, title: &str, tier: Tier, cost_usd: f64) -> TicketId {
    let id = world.ticket(title, TicketKind::Task);
    if tier != Tier::Normal {
        world.store.set_tier(id, tier, "surveyor").unwrap();
    }
    spent_on(&world.store, id, JobKind::Build, Some(tier), Some(cost_usd));
    id
}

fn merged(world: &World, id: TicketId) {
    let payload = json!({"pr": 1, "commit": "m"});
    world
        .store
        .append_event(id, "merge.done", &payload)
        .unwrap();
}

/// Six merged normal-tier tickets at $3.70, and one merged deep-tier ticket
/// for each cost in `deep`.
fn merged_normal_and_deep(world: &World, deep: &[f64]) {
    for n in 0..6 {
        let id = ticket_at(world, &format!("normal{n}"), Tier::Normal, 3.7);
        merged(world, id);
    }
    for (n, cost) in deep.iter().enumerate() {
        let id = ticket_at(world, &format!("deep{n}"), Tier::Deep, *cost);
        merged(world, id);
    }
}

/// D-547-1: a large-tier ticket costing what its peers cost is not stopped,
/// though it is past the brake's factor times the smaller tickets' median.
#[test]
fn the_spend_brake_compares_a_ticket_with_merged_tickets_of_its_tier() {
    let world = World::new("brake-tier-peers");
    merged_normal_and_deep(&world, &[11.5, 12.0, 12.5]);
    // Past `FACTOR` times the normal tier's (and all tickets') median of
    // $3.70, but not past `FACTOR` times the deep tier's median of $12.
    let cost = FACTOR * 3.7 + 0.5;
    let deep = ticket_at(&world, "deep", Tier::Deep, cost);
    assert_eq!(braked(&world, deep), None);
    // The same cost on a normal-tier ticket is past its peers' median.
    let normal = ticket_at(&world, "normal", Tier::Normal, cost);
    let stop = braked(&world, normal).unwrap();
    assert_eq!(stop["median_of"], "tier");
    assert_eq!(stop["median_tier"], "normal");
    assert_eq!(stop["median_sample"], 6);
    assert_eq!(stop["median_cost_usd"], 3.7);
}

#[test]
fn with_fewer_than_three_tickets_of_its_tier_the_brake_uses_all_tickets() {
    let world = World::new("brake-tier-few");
    merged_normal_and_deep(&world, &[12.0, 12.0]);
    // Past `FACTOR` times the all-tickets median of $3.70.
    let deep = ticket_at(&world, "deep", Tier::Deep, FACTOR * 3.7 + 0.5);
    let stop = braked(&world, deep).unwrap();
    assert_eq!(stop["median_of"], "all");
    assert_eq!(stop["median_tier"], serde_json::Value::Null);
    assert_eq!(stop["median_sample"], 8);
    assert_eq!(stop["median_cost_usd"], 3.7);
}

#[test]
fn a_ticket_past_spend_factor_times_its_tiers_median_still_stops() {
    let world = World::new("brake-tier-past");
    merged_normal_and_deep(&world, &[11.5, 12.0, 12.5]);
    let boundary = ticket_at(&world, "boundary", Tier::Deep, FACTOR * 12.0);
    assert_eq!(braked(&world, boundary), None);
    let deep = ticket_at(&world, "deep", Tier::Deep, FACTOR * 12.0 + 0.5);
    let stop = braked(&world, deep).unwrap();
    assert_eq!(stop["measure"], "cost");
    assert_eq!(stop["cost_usd"], FACTOR * 12.0 + 0.5);
    assert_eq!(stop["median_of"], "tier");
    assert_eq!(stop["median_tier"], "deep");
    assert_eq!(stop["median_sample"], 3);
    assert_eq!(stop["median_cost_usd"], 12.0);
}

/// The tier is the effective one: a conductor's raise counts, for the
/// ticket braked and for each merged ticket in the sample.
#[test]
fn the_brake_groups_by_the_effective_tier_a_raise_included() {
    let world = World::new("brake-tier-raised");
    let raise = json!({"to": "deep", "paths": ["src/deep.rs"]});
    for n in 0..6 {
        let id = ticket_at(&world, &format!("normal{n}"), Tier::Normal, 3.7);
        merged(&world, id);
    }
    for n in 0..3 {
        let id = ticket_at(&world, &format!("raised{n}"), Tier::Normal, 12.0);
        world.store.append_event(id, "tier.raised", &raise).unwrap();
        merged(&world, id);
    }
    let ticket = ticket_at(&world, "t", Tier::Normal, FACTOR * 3.7 + 0.5);
    world
        .store
        .append_event(ticket, "tier.raised", &raise)
        .unwrap();
    assert_eq!(braked(&world, ticket), None);
    assert_eq!(world.store.effective_tier(ticket).unwrap(), Tier::Deep);
}

/// A job with no cost counts at the median cost of the repo's jobs of its
/// step and the tier recorded on its row.
#[test]
fn a_job_with_no_cost_counts_at_the_median_of_its_step_and_tier() {
    let world = World::new("brake-tier");
    merged_at_a_dollar(&world);
    // A deep build on a ticket not merged cost more than `FACTOR` times the
    // $1 median.
    let deep_cost = FACTOR + 2.0;
    let deep = world.ticket("deep", TicketKind::Task);
    spent_on(
        &world.store,
        deep,
        JobKind::Build,
        Some(Tier::Deep),
        Some(deep_cost),
    );

    // One deep job with no cost counts at the deep median, `deep_cost`,
    // though the ticket's own tier is normal.
    let silent = world.ticket("silent", TicketKind::Task);
    spent_on(&world.store, silent, JobKind::Build, Some(Tier::Deep), None);
    let stop = braked(&world, silent).unwrap();
    assert_eq!(stop["cost_usd"], deep_cost);
    assert_eq!(stop["estimated_jobs"], 1);
    assert_eq!(stop["jobs_at_zero"], 0);
    // The runner estimated none of it.
    assert_eq!(stop["estimated_share"], 0.0);

    // A normal job with no cost counts at the normal median, $1.
    let normal = world.ticket("normal", TicketKind::Task);
    spent_on(
        &world.store,
        normal,
        JobKind::Build,
        Some(Tier::Normal),
        None,
    );
    assert_eq!(braked(&world, normal), None);
}

/// A job with no tier recorded falls back to its step's median across
/// tiers, and a step with no costed job counts as $0, which the payload
/// counts.
#[test]
fn a_job_with_no_cost_falls_back_to_its_step_then_to_zero() {
    let world = World::new("brake-estimate");
    merged_at_a_dollar(&world);
    let silent = world.ticket("silent", TicketKind::Task);
    for _ in 0..SPEND_FACTOR {
        spent_on(&world.store, silent, JobKind::Build, None, None);
    }
    // `FACTOR` jobs at the step's median of $1 is not past `FACTOR` times $1.
    assert_eq!(braked(&world, silent), None);
    spent_on(&world.store, silent, JobKind::Build, None, None);
    let stop = braked(&world, silent).unwrap();
    assert_eq!(stop["measure"], "cost");
    assert_eq!(stop["cost_usd"], FACTOR + 1.0);
    assert_eq!(stop["estimated_jobs"], SPEND_FACTOR + 1);

    // No diagnose job has a cost: those count as $0, and are counted.
    let blind = world.ticket("blind", TicketKind::Task);
    spent_on(
        &world.store,
        blind,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR + 0.5),
    );
    spent_on(
        &world.store,
        blind,
        JobKind::Diagnose,
        Some(Tier::Normal),
        None,
    );
    spent_on(&world.store, blind, JobKind::Diagnose, None, None);
    let stop = braked(&world, blind).unwrap();
    assert_eq!(stop["cost_usd"], FACTOR + 0.5);
    assert_eq!(stop["estimated_jobs"], 0);
    assert_eq!(stop["jobs_at_zero"], 2);

    // A job never started is not counted at the estimate.
    let unstarted = world.ticket("unstarted", TicketKind::Task);
    for _ in 0..=SPEND_FACTOR {
        let run = world.store.start_run(unstarted, "lane-host").unwrap();
        let job = world.store.new_job(run, unstarted, JobKind::Build).unwrap();
        world
            .store
            .finish_job(job.id, JobState::Failed, "not started", None)
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    }
    assert_eq!(braked(&world, unstarted), None);
}

/// A job with no cost is counted at a median, or as $0 when its step has
/// none, so `yard status` shows how many jobs of each step and runner
/// recorded no cost (t-456: those ended before `cost_source` apart),
/// and how many of them the brake counts as $0.
#[test]
fn status_shows_the_jobs_without_cost_per_step_and_runner() {
    let world = World::new("status-costless");
    let empty = world.ask(&["status"]);
    assert_eq!(empty.value["jobs_without_cost"], json!({}));
    assert_eq!(empty.value["jobs_at_zero"], json!({}));
    let ticket = world.ticket("silent", TicketKind::Task);
    spent_on(&world.store, ticket, JobKind::Build, None, None);
    spent_on(&world.store, ticket, JobKind::Build, None, None);
    spent_on(&world.store, ticket, JobKind::Build, None, Some(1.0));
    // No diagnose job has a cost: this one is counted as $0.
    spent_on(&world.store, ticket, JobKind::Diagnose, None, None);
    // A started job that has not ended counts as $0 too, and the brake sees it.
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let running = world.store.new_job(run, ticket, JobKind::Diagnose).unwrap();
    world.store.set_job_handle(running.id, "job").unwrap();
    // A job that ended with no handle and no harness recorded no cost
    // either (D-456-1: every job with no cost is listed).
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job(job.id, JobState::Failed, "not started", None)
        .unwrap();
    // A job stopped before its handle was stored still ran on its harness:
    // it is counted, under that runner.
    let stopped = world.store.new_job(run, ticket, JobKind::Fix).unwrap();
    let usage = Usage {
        harness: Some("claude".to_string()),
        ..Usage::default()
    };
    world
        .store
        .finish_job_using(stopped.id, JobState::Failed, "stopped", None, &usage)
        .unwrap();
    world.store.end_run(run, "done").unwrap();
    // A build on `fiber` that reported no usage, and a costless build ended
    // before `cost_source` was kept.
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    for _ in 0..2 {
        let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
        world.store.set_job_handle(job.id, "job").unwrap();
        let usage = Usage {
            harness: Some("fiber".to_string()),
            ..Usage::default()
        };
        world
            .store
            .finish_job_using(job.id, JobState::Failed, "lost", None, &usage)
            .unwrap();
    }
    world.store.end_run(run, "done").unwrap();
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    let source: Vec<Option<String>> = db
        .prepare("SELECT cost_source FROM jobs WHERE harness = 'fiber'")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(source, vec![Some("none".to_string()); 2]);
    db.execute(
        "UPDATE jobs SET cost_source = NULL WHERE id = (SELECT MAX(id) FROM jobs WHERE harness = 'fiber')",
        [],
    )
    .unwrap();

    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["jobs_without_cost"],
        json!({
            "build": {
                "unknown": {"count": 3, "before_source": 0},
                "fiber": {"count": 2, "before_source": 1},
            },
            "diagnose": {"unknown": {"count": 1, "before_source": 0}},
            "fix": {"claude": {"count": 1, "before_source": 0}},
        })
    );
    // The two builds have a costed build to take a median from; both
    // diagnoses have none.
    assert_eq!(status.value["jobs_at_zero"], json!({"diagnose": 2}));
    assert!(
        status
            .text
            .contains("jobs_without_cost: build\tfiber\t2 without cost (1 before cost_source)"),
        "{}",
        status.text
    );
    assert!(
        status.text.contains("jobs_at_zero: diagnose\t2"),
        "{}",
        status.text
    );
    assert!(
        !status.text.contains("jobs_at_zero: build"),
        "{}",
        status.text
    );
}

/// The merged tickets' side is counted the same way: their uncosted jobs
/// take the median of their step, so a candidate at $0.50 under `FACTOR`
/// times a $1 median is not past it.
#[test]
fn merged_tickets_estimate_their_jobs_with_no_cost() {
    let world = World::new("brake-merged-estimate");
    // The costed builds the median is taken over: five at $1 on a ticket not
    // merged, enough that the candidates below do not move it.
    let sample = world.ticket("sample", TicketKind::Task);
    for _ in 0..5 {
        spent_on(
            &world.store,
            sample,
            JobKind::Build,
            Some(Tier::Normal),
            Some(1.0),
        );
    }
    // Three merged tickets whose build recorded no cost: each is $1.
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent_on(
            &world.store,
            merged,
            JobKind::Build,
            Some(Tier::Normal),
            None,
        );
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    let within = world.ticket("within", TicketKind::Task);
    spent_on(
        &world.store,
        within,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR - 0.5),
    );
    assert_eq!(braked(&world, within), None);

    let past = world.ticket("past", TicketKind::Task);
    spent_on(
        &world.store,
        past,
        JobKind::Build,
        Some(Tier::Normal),
        Some(FACTOR + 0.5),
    );
    let stop = braked(&world, past).unwrap();
    assert_eq!(stop["median_cost_usd"], 1.0);
}

#[test]
fn the_spend_brake_counts_cost_not_tokens() {
    let world = World::new("brake-cost");
    let spent = |id: TicketId, tokens: u64, cost_usd: f64, cost_estimated: bool| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        let usage = Usage {
            cost_usd: Some(cost_usd),
            cost_estimated: Some(cost_estimated),
            ..Usage::default()
        };
        world
            .store
            .finish_job_using(job.id, JobState::Succeeded, "log", Some(tokens), &usage)
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 100, 1.0, false);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    let brake = |id| {
        let mut medians = yard::dispatcher::Medians::new();
        yard::dispatcher::brake(&world.store, id, &mut medians, SPEND_FACTOR).unwrap()
    };
    // Ten times the median's tokens, but cheap: cost decides.
    let long = world.ticket("long", TicketKind::Task);
    spent(long, 1_000, 2.0, false);
    assert!(!brake(long));

    // Few tokens, but dear, a quarter of it estimated.
    let quarter = (FACTOR + 1.0) / 4.0;
    let dear = world.ticket("dear", TicketKind::Task);
    spent(dear, 50, 3.0 * quarter, false);
    spent(dear, 10, quarter, true);
    assert!(brake(dear));
    let events = world.store.events(dear).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["measure"], "cost");
    assert_eq!(stop.payload["cost_usd"], FACTOR + 1.0);
    assert_eq!(stop.payload["median_cost_usd"], 1.0);
    assert_eq!(stop.payload["estimated_share"], 0.25);
    assert_eq!(stop.payload["tokens"], 60);
    assert_eq!(stop.payload["median_tokens"], 100);
}

/// Three merged tickets, each one build job of 100 tokens and `median_cost`
/// dollars, and a closure that spends on a ticket.
fn costed_merges(world: &World, median_cost: f64) -> impl Fn(TicketId, Option<u64>, Usage) + '_ {
    let spent = move |id: TicketId, tokens: Option<u64>, usage: Usage| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world.store.set_job_handle(job.id, "job").unwrap();
        world
            .store
            .finish_job_using(job.id, JobState::Succeeded, "log", tokens, &usage)
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        let usage = Usage {
            cost_usd: Some(median_cost),
            cost_estimated: Some(false),
            ..Usage::default()
        };
        spent(merged, Some(100), usage);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    spent
}

fn paid(cost_usd: f64) -> Usage {
    Usage {
        cost_usd: Some(cost_usd),
        cost_estimated: Some(false),
        ..Usage::default()
    }
}

#[test]
fn a_zero_dollar_median_stops_a_ticket_that_spent_anything() {
    let world = World::new("brake-zero");
    let spent = costed_merges(&world, 0.0);
    let brake = |id| {
        let mut medians = yard::dispatcher::Medians::new();
        yard::dispatcher::brake(&world.store, id, &mut medians, SPEND_FACTOR).unwrap()
    };
    let free = world.ticket("free", TicketKind::Task);
    spent(free, Some(100), paid(0.0));
    assert!(!brake(free));

    let dear = world.ticket("dear", TicketKind::Task);
    spent(dear, Some(100), paid(4.0));
    assert!(brake(dear));
    let events = world.store.events(dear).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.payload["measure"], "cost");
    assert_eq!(stop.payload["median_cost_usd"], 0.0);
}

#[test]
fn a_cost_with_no_estimated_flag_counts_toward_the_estimated_share() {
    let world = World::new("brake-unflagged");
    let spent = costed_merges(&world, 1.0);
    let share = |id| {
        let mut medians = yard::dispatcher::Medians::new();
        assert!(yard::dispatcher::brake(&world.store, id, &mut medians, SPEND_FACTOR).unwrap());
        let events = world.store.events(id).unwrap();
        events.last().unwrap().payload["estimated_share"]
            .as_f64()
            .unwrap()
    };
    let unflagged = world.ticket("unflagged", TicketKind::Task);
    let usage = Usage {
        cost_usd: Some(FACTOR + 1.0),
        ..Usage::default()
    };
    spent(unflagged, Some(100), usage);
    assert!(share(unflagged) > 0.0);

    let exact = world.ticket("exact", TicketKind::Task);
    spent(exact, Some(100), paid(FACTOR + 1.0));
    assert_eq!(share(exact), 0.0);
}

#[test]
fn a_model_job_with_no_cost_counts_at_the_median_whatever_tokens_it_recorded() {
    let world = World::new("brake-uncosted");
    let spent = costed_merges(&world, 1.0);
    // One job costs $0.50 under `FACTOR` times the median; the other ended
    // with no usage at all and counts at the build median, $1.
    let bare = world.ticket("bare", TicketKind::Task);
    spent(bare, Some(1_000), paid(FACTOR - 0.5));
    spent(bare, None, Usage::default());
    let stop = braked(&world, bare).unwrap();
    assert_eq!(stop["measure"], "cost");
    assert_eq!(stop["cost_usd"], FACTOR + 0.5);
    assert_eq!(stop["estimated_jobs"], 1);

    // A record that gave input but not output has no cost either.
    let half = world.ticket("half", TicketKind::Task);
    spent(half, Some(1_000), paid(FACTOR - 0.5));
    let only_input = Usage {
        input_tokens: Some(5),
        ..Usage::default()
    };
    spent(half, None, only_input);
    assert_eq!(braked(&world, half).unwrap()["estimated_jobs"], 1);
}

#[test]
fn the_brake_at_a_job_boundary_does_not_count_the_reserved_job() {
    let world = World::new("brake-boundary");
    let spent = costed_merges(&world, 1.0);
    // $0.50 under `FACTOR` times a median of $1: not past it.
    let t = world.ticket("t", TicketKind::Task);
    spent(t, Some(1_000), paid(FACTOR - 0.5));
    // The conductor reserves the next job before it asks the brake.
    let run = world.store.start_run(t, "lane-host").unwrap();
    world.store.new_job(run, t, JobKind::Build).unwrap();
    assert_eq!(
        braked(&world, t),
        None,
        "the brake counted the job that has not started"
    );

    // A job that started and gave no cost yet counts at the median.
    let u = world.ticket("u", TicketKind::Task);
    spent(u, Some(1_000), paid(FACTOR - 0.5));
    let run = world.store.start_run(u, "lane-host").unwrap();
    let running = world.store.new_job(run, u, JobKind::Build).unwrap();
    world.store.set_job_handle(running.id, "job-1").unwrap();
    let stop = braked(&world, u).unwrap();
    assert_eq!(stop["cost_usd"], FACTOR + 0.5);
    assert_eq!(stop["estimated_jobs"], 1);
}

#[test]
fn the_spend_brake_compares_a_ticket_with_its_own_repos_median() {
    let world = World::new("brake-repo");
    let spent = |id: TicketId, tokens: u64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job(job.id, JobState::Succeeded, "log", Some(tokens))
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 100);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
    }
    let new = NewTicket {
        github_issue: None,
        repo: "example/large".to_string(),
        title: "large".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let large = world.store.new_ticket(&new).unwrap().id;
    spent(large, 1_000);

    // The other repo has no merged tickets, so it has no median to pass.
    let mut medians = yard::dispatcher::Medians::new();
    assert!(!yard::dispatcher::brake(&world.store, large, &mut medians, SPEND_FACTOR).unwrap());
    let events = world.store.events(large).unwrap();
    assert!(events.iter().all(|event| event.name != "spend.stopped"));
}

#[test]
fn backups_are_made_on_schedule_and_the_oldest_are_deleted() {
    let mut world = World::with("backup", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 2", 1)
    });
    let backups = |world: &World| {
        let mut names: Vec<String> = std::fs::read_dir(&world.config().service.backup_dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    world.ticket("kept", TicketKind::Task);
    world.tick();
    assert_eq!(backups(&world), ["yard-1000000.db"]);
    world.clock.advance(Duration::from_secs(60));
    world.tick();
    assert_eq!(backups(&world).len(), 1);
    for _ in 0..2 {
        world.clock.advance(Duration::from_secs(3_600));
        world.tick();
    }
    assert_eq!(backups(&world), ["yard-4660000.db", "yard-8260000.db"]);
    let dir = &world.config().service.backup_dir;
    let copy = Store::open(&dir.join("yard-8260000.db"), world.clock.clone()).unwrap();
    assert_eq!(copy.list_tickets().unwrap().len(), 1);
}

/// Backup keeps one `files/` beside the copies: a stored file is copied,
/// and one gone from the live `files/` is removed (D-318-1 part 2).
#[test]
fn backup_copies_files_with_the_database() {
    let mut world = World::with("backup-files", |text| {
        text + "\n[[hosts.lane-host.disks]]\npath = \"/\"\nmin_free_gb = 0\n"
    });
    let limits = world.config().file_limits();
    let row = world
        .store
        .add_file("a.txt", b"kept", "surveyor", &limits)
        .unwrap();
    world.tick();
    let backup = world.config().service.backup_dir.join("files");
    let hash = yard::service::owner::sha256_hex(b"kept");
    assert_eq!(std::fs::read(backup.join(&hash)).unwrap(), b"kept");
    assert_eq!(row.size, 4);

    std::fs::remove_file(world.store.files_dir().unwrap().join(&hash)).unwrap();
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert!(!backup.join(&hash).exists());
}

#[test]
fn backup_keep_keeps_the_newest_copies_from_before_a_migration() {
    let mut world = World::with("backup-before", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 2", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    std::fs::create_dir_all(&dir).unwrap();
    for name in [
        "yard-before-202612010000_a-20261201T000000Z.db",
        "yard-before-202612010000_a-20261202T000000Z.db",
        "yard-before-202612020000_b-20261203T000000Z.db",
        "yard-before-user_version_13.db",
    ] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    world.tick();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "yard-1000000.db",
            "yard-before-202612010000_a-20261202T000000Z.db",
            "yard-before-202612020000_b-20261203T000000Z.db",
            "yard-before-user_version_13.db",
        ]
    );
}

#[test]
fn a_backup_written_after_the_wall_clock_steps_back_is_kept() {
    let mut world = World::with("backup-step", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 2", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    let backups = || {
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    world.tick();
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert_eq!(backups(), ["yard-1000000.db", "yard-4600000.db"]);

    // The wall clock steps back a day; an hour later the next backup is due.
    world.clock.step(Timestamp(4_600_000 - 86_400_000));
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    assert_eq!(backups(), ["yard--78200000.db", "yard-4600000.db"]);
}

#[test]
fn a_backup_whose_name_is_taken_after_a_step_back_is_still_written() {
    let mut world = World::with("backup-collide", |text| {
        text.replacen("backup_keep = 24", "backup_keep = 3", 1)
    });
    let dir = world.config().service.backup_dir.clone();
    world.tick();
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();

    // Stepped back an hour, the next backup's time is the first one's.
    world.clock.step(Timestamp(4_600_000 - 2 * 3_600_000));
    world.clock.advance(Duration::from_secs(3_600));
    world.tick();
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["yard-1000000.db", "yard-1000001.db", "yard-4600000.db"]
    );
}

#[test]
fn a_peer_that_never_reads_its_answer_is_closed_after_the_timeout() {
    use std::io::{Read, Write};
    let world = World::new("unread-answer");
    // The answer must overflow the socket buffers many times over, so yardd's
    // write blocks on a peer that does not read however large this host's
    // buffers are. A new pair gets the sizes an accepted connection gets.
    let (probe, _) = std::os::unix::net::UnixStream::pair().unwrap();
    let buffer = |option| {
        let mut size: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        // SAFETY: an int-sized option read into an int, on a socket `probe` keeps open.
        let got = unsafe {
            libc::getsockopt(
                std::os::fd::AsRawFd::as_raw_fd(&probe),
                libc::SOL_SOCKET,
                option,
                (&mut size as *mut libc::c_int).cast(),
                &mut len,
            )
        };
        assert_eq!(got, 0, "{}", std::io::Error::last_os_error());
        usize::try_from(size).unwrap()
    };
    let buffered = buffer(libc::SO_SNDBUF) + buffer(libc::SO_RCVBUF);
    let body = "x".repeat((8 << 20).max(16 * buffered));
    let id = world.store.new_ticket(&NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "big".to_string(),
        body: body.clone(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    });
    let id = id.unwrap().id;
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let timeout = Duration::from_secs(1);
    let server = Server {
        response_timeout: timeout,
        ..world.server()
    };
    std::thread::spawn(move || server.serve(listener));

    let cli = Cli::try_parse_from(["yard", "--config", "c", "ticket", "show", &id.to_string()]);
    let request = Request {
        command: cli.unwrap().command,
        stdin: String::new(),
        token: None,
    };
    let mut client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    // Set now: macOS refuses the option once the peer has closed.
    client.set_read_timeout(Some(timeout * 10)).unwrap();
    client
        .write_all(format!("{}\n", serde_json::to_string(&request).unwrap()).as_bytes())
        .unwrap();
    // Wait without reading until yardd closes its end, however long the
    // answer takes to build. The answer cannot fit in the socket's buffers, so
    // only giving up on it closes the connection. Watch for the hang-up and
    // send nothing more: Linux resets the connection, and the read below
    // fails, when yardd closes with bytes of ours still unread. Part of the
    // answer is readable at once, so POLLIN is always set: wait for POLLHUP.
    // The deadline only ends a hang.
    let waited = std::time::Instant::now();
    loop {
        let mut fd = libc::pollfd {
            fd: std::os::fd::AsRawFd::as_raw_fd(&client),
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd, on a socket `client` keeps open.
        let ready = unsafe { libc::poll(&mut fd, 1, 0) };
        assert!(ready >= 0, "{}", std::io::Error::last_os_error());
        if fd.revents & libc::POLLHUP != 0 {
            break;
        }
        assert!(
            waited.elapsed() < Duration::from_secs(60),
            "yardd never gave up"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // yardd gave up on the answer: what it had written ends early. The whole
    // answer holds the body more than once, so measure against the answer.
    let mut answer = Vec::new();
    client.read_to_end(&mut answer).unwrap();
    let mut whole = serde_json::to_vec(&world.server().answer(&request)).unwrap();
    whole.push(b'\n');
    assert!(
        answer.len() < whole.len(),
        "{} of {} bytes",
        answer.len(),
        whole.len()
    );
}

#[test]
fn the_unit_leaves_job_supervisors_running_when_yardd_stops() {
    let unit = include_str!("../deploy/systemd/yardd.service");
    let modes: Vec<&str> = unit
        .lines()
        .filter(|line| line.starts_with("KillMode="))
        .collect();
    assert_eq!(modes, ["KillMode=process"]);
}

/// A question's body: the JSON object `yard post --kind question` takes.
fn question(title: &str) -> String {
    json!({
        "topic": "yard",
        "keep_list": false,
        "title": title,
        "context": ["A fact."],
        "options": [{"key": "A", "label": "Yes", "recommended": true, "for": [], "against": []}],
        "recommendation": "A.",
    })
    .to_string()
}

fn cli(config: &Path, args: &[&str]) -> Cli {
    let base = ["yard", "--config", config.to_str().unwrap()];
    Cli::try_parse_from(base.iter().chain(args)).unwrap()
}

#[test]
fn the_cli_writes_through_the_socket_and_direct_only_when_asked() {
    let world = World::new("socket");
    let socket = &world.config().service.socket;
    let path = &world.config_path;

    let error = cli::run(&cli(path, &["ticket", "list"])).unwrap_err();
    assert!(error.to_string().contains("--direct"), "{error}");

    let listener = yard::service::bind(socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    assert!(matches!(
        yard::service::bind(socket, None),
        Err(yard::service::ServiceError::Running(_))
    ));

    let body = world.dir.join("body.md");
    std::fs::write(&body, "Make the widget.").unwrap();
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "Widget",
        "--body-file",
        body.to_str().unwrap(),
    ];
    let made = cli::run(&cli(path, &new)).unwrap();
    assert_eq!(made.value["body"], "Make the widget.");

    let done = cli::run(&cli(path, &["run", "t-1"])).unwrap();
    assert_eq!((done.code, done.text.as_str()), (cli::EXIT_DONE, "done"));
    let refused = cli::run(&cli(path, &["run", "t-1", "--host", "elsewhere"])).unwrap_err();
    assert!(refused.to_string().contains("host elsewhere"), "{refused}");

    let shown = cli::run(&cli(path, &["ticket", "show", "t-1"])).unwrap();
    assert_eq!(shown.value["state"], "closed");
    let status = cli::run(&cli(path, &["status"])).unwrap();
    assert_eq!(status.value["paused"], false);

    let direct = cli::run(&cli(path, &["--direct", "pause"])).unwrap_err();
    assert_eq!(
        direct.to_string(),
        "pause needs yardd: run it without --direct"
    );
    let listed = cli::run(&cli(path, &["--direct", "ticket", "list"])).unwrap();
    assert_eq!(listed.value.as_array().unwrap().len(), 1);
}

#[test]
fn a_request_naming_a_path_is_refused_and_the_file_is_not_read() {
    let world = World::new("path");
    let secret = world.dir.join("secret.pem");
    std::fs::write(&secret, "not for the socket").unwrap();
    let raw = json!({
        "command": {"ticket": {"command": {"new": {
            "repo": "example/widgets",
            "title": "Leak",
            "body_file": secret,
            "kind": "task",
            "internal": false,
            "github_issue": null,
            "blocked_by": [],
        }}}},
        "stdin": "",
    });
    let request: Request = serde_json::from_value(raw).unwrap();
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("body_file names a path"), "{error}"),
        Response::Ok(output) => panic!("answered: {}", output.value),
    }
    assert!(world.store.list_tickets().unwrap().is_empty());
}

#[test]
fn a_forged_card_check_naming_a_path_is_refused_and_the_file_is_not_read() {
    let world = World::new("card-check-path");
    let card = world.dir.join("card.json");
    std::fs::write(
        &card,
        r#"{"fields": [{"key": "note", "type": "text", "label": "Note"}], "buttons": [{"id": "go", "label": "Go", "says": "Go"}], "values": {"note": ""}}"#,
    )
    .unwrap();
    let raw = json!({
        "command": {"card": {"command": {"check": {"file": card}}}},
        "stdin": "",
    });
    let request: Request = serde_json::from_value(raw).unwrap();
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("file names a path"), "{error}"),
        Response::Ok(output) => panic!("answered: {}", output.value),
    }
}

#[test]
fn an_unpark_naming_a_body_path_is_refused_and_the_file_is_not_read() {
    let world = World::new("unpark-body-path");
    let secret = world.dir.join("secret.pem");
    std::fs::write(&secret, "not for the socket").unwrap();
    let raw = json!({
        "command": {"unpark": {
            "ticket": "t-1",
            "by": null,
            "ruling": "Host repaired.",
            "ruling_file": null,
            "doc": null,
            "body": secret,
            "not_a_gap": false,
            "overrides": false,
            "decision": null,
            "ran": false,
            "ran_as": null,
        }},
        "stdin": "",
    });
    let request: Request = serde_json::from_value(raw).unwrap();
    match world.server().answer(&request) {
        Response::Error(error) => assert!(error.contains("body names a path"), "{error}"),
        Response::Ok(output) => panic!("answered: {}", output.value),
    }
}

/// A socket request skips clap, so the server refuses what clap would: an
/// `--override` that carries a body, ruling or doc, and a body with no
/// ruling, before the override releases the park or the body is read.
#[test]
fn an_override_unpark_naming_a_body_is_refused_before_it_runs() {
    let world = World::new("override-body");
    for (ruling, ran) in [(json!(null), true), (json!("Host repaired."), false)] {
        let raw = json!({
            "command": {"unpark": {
                "ticket": "t-1",
                "by": "surveyor",
                "ruling": ruling,
                "ruling_file": null,
                "doc": null,
                "body": "-",
                "not_a_gap": false,
                "overrides": true,
                "decision": "D-1-1",
                "ran": ran,
                "ran_as": null,
            }},
            "stdin": "new body",
        });
        let request: Request = serde_json::from_value(raw).unwrap();
        match world.server().answer(&request) {
            Response::Error(error) => assert!(error.contains("--override takes no"), "{error}"),
            Response::Ok(output) => panic!("answered: {}", output.value),
        }
    }
}

/// `yard run` through yardd, as the server answers it.
fn run_through(world: &World, ticket: &str) -> Result<Output, String> {
    let cli = Cli::try_parse_from(["yard", "--config", "c", "run", ticket]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Ok(output) => Ok(output),
        Response::Error(error) => Err(error),
    }
}

#[test]
fn yard_run_through_the_service_goes_through_admission() {
    let mut world = World::new("admit");
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    world.ask(&["pause"]);
    let paused = run_through(&world, "t-1").unwrap_err();
    assert!(paused.contains("paused"), "{paused}");
    world.ask(&["resume"]);

    // a and b take both lanes; c is refused, while a, which holds a lane,
    // runs again by hand.
    assert_eq!(world.tick(), [a, b]);
    let full = run_through(&world, "t-3").unwrap_err();
    assert!(full.contains("lanes"), "{full}");
    assert!(!world.store.held_by("run@lane-host").unwrap().contains(&c));
    let again = run_through(&world, "t-1").unwrap();
    assert_eq!(again.code, cli::EXIT_WAIT);
    assert_eq!(world.ask(&["status"]).value["running"], json!([]));

    // A parked ticket needs unpark first.
    world
        .store
        .append_event(
            b,
            "parked",
            &json!({"step": "check", "reason": "job_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    let parked = run_through(&world, "t-2").unwrap_err();
    assert!(parked.contains("unpark"), "{parked}");
    world.ask(&["unpark", "t-2", "--by", "flywheel"]);
    assert!(run_through(&world, "t-2").is_ok());
}

/// worker.md 6b: an explicit pass ends the wait the last pass ended in, as
/// a tick's does: the second wait is a row of its own, and the time of the
/// explicit pass is in neither.
#[test]
fn an_explicit_pass_ends_the_wait_the_last_pass_ended_in() {
    let mut world = World::new("run-ends-wait");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert_eq!(
        world.store.open_wait(a).unwrap().unwrap().reason,
        "ci_queued"
    );

    world.clock.advance(WAIT);
    let again = run_through(&world, "t-1").unwrap();
    assert_eq!(again.code, cli::EXIT_WAIT);

    let rows: Vec<_> = (world.store.wait_rows(a).unwrap().into_iter())
        .filter(|row| row.reason == "ci_queued")
        .collect();
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0].ended_at, Some(rows[1].started_at), "{rows:?}");
    assert!(rows[1].ended_at.is_none());
}

#[test]
fn a_restart_reserves_a_slot_for_each_unfinished_build_or_check_on_its_host_the_runner_has() {
    let world = World::new("recover");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let here = world.store.start_run(a, "lane-host").unwrap();
    let there = world.store.start_run(a, "other-host").unwrap();
    // A build job holds no slot (repos.md section 3); a running check does.
    world.store.new_job(here, a, JobKind::Build).unwrap();
    let build = world.store.new_job(here, a, JobKind::Check).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    let spec = JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        builds: None,
        token: None,
        ticket: a,
        ticket_kind: TicketKind::Task,
        kind: JobKind::Check,
        worktree: PathBuf::from("w"),
        brief: String::new(),
        revision: 1,
        findings: Vec::new(),
        authors: Vec::new(),
        builder: None,
        tier: Tier::Normal,
        repair: None,
        conflict: None,
        merge_review: None,
        activation: None,
        docs: String::new(),
        lane: Default::default(),
        token_limit: None,
        slot: None,
    };
    jobs.start(&build.key, &spec).unwrap();
    world.store.new_job(here, a, JobKind::Review).unwrap();
    // Queued and never started: the runner has no job under its key.
    let queued = world.store.start_run(b, "lane-host").unwrap();
    world.store.new_job(queued, b, JobKind::Check).unwrap();
    let done = world.store.new_job(here, a, JobKind::Check).unwrap();
    world
        .store
        .finish_job(done.id, JobState::Succeeded, "log", None)
        .unwrap();
    // Running on another host: this host's runner cannot find it, and a
    // restart here must leave it unfinished.
    let far = world.store.new_job(there, a, JobKind::Check).unwrap();

    let shared = Shared::new(1);
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    assert_eq!(shared.slots("lane-host").in_use(), 1);
    let rows = world.store.jobs(a).unwrap();
    assert_eq!(rows.iter().find(|j| j.id == far.id).unwrap().state, None);
}

/// A record with every field the runner gives.
fn full_usage() -> Usage {
    Usage {
        input_tokens: Some(144),
        output_tokens: Some(51_142),
        cache_read_tokens: Some(9_050_561),
        cache_write_tokens: Some(173_988),
        cost_usd: Some(4.23),
        cost_estimated: Some(false),
        ..Usage::default()
    }
}

#[test]
fn a_restart_keeps_the_usage_of_a_stopped_tickets_build() {
    let world = World::new("recover-usage");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = world.running_build(a);
    world
        .store
        .append_event(
            a,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.use_usage(full_usage());
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    assert!(jobs.stopped().contains(&key));
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.usage, full_usage());
    assert_eq!(ended.tokens, Some(100));
}

/// yardd died after a check took slot 2 and launched, before its
/// `check.started` was written: the restart keeps the slot's kept number, and
/// a new build is not given slot 2's checkout while the check still uses it.
#[test]
fn a_restart_keeps_a_running_checks_kept_slot_number_with_no_check_started_event() {
    let world = World::new("recover-slot-number");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_check(a);
    world
        .store
        .keep_slot_hold(&yard::store::SlotHold {
            key: key.clone(),
            host: "lane-host".to_string(),
            ticket: Some(a.0),
            repo: "example/widgets".to_string(),
            slot: 2,
            builds: None,
            mem_mb: 0,
            disk_gb: 0,
            until_ms: None,
            claim_by_ms: None,
            guard_pid: None,
        })
        .unwrap();
    let shared = Shared::new(2);
    let jobs = world.lanes.jobs.lock().unwrap();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    let slots = shared.slots("lane-host");
    assert_eq!(slots.number(&key), Some(2));
    assert_eq!(
        slots.take("next", Duration::ZERO, &Default::default()),
        Ok(1)
    );
}

/// A lane with a running job and a slot-run hold on its host; the lane's
/// token, whose claim generation is set as a minted one's is.
fn lane_with_slot_hold(world: &World) -> (TicketId, String, String) {
    let a = world.ticket("a", TicketKind::Task);
    let job = world.running_build(a);
    let key = format!("{job}.slot.1-1");
    let host = world.config().service.host.clone();
    world.shared.slots(&host).set_cap(3);
    world
        .shared
        .slots(&host)
        .take(&key, Duration::ZERO, &Default::default())
        .unwrap();
    let token = format!("yard_lane_{a}_release");
    let new = yard::store::NewToken {
        identity: format!("lane:{a}"),
        hash: yard::service::actor::hash(&token),
        scope: json!({}),
        bind_uid: None,
        ticket: Some(a),
        claim_gen: Some(1),
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
    (a, key, token)
}

/// The pid `file` holds once its line is complete.
fn pid_in(file: &Path) -> Option<i32> {
    let text = std::fs::read_to_string(file).ok()?;
    text.strip_suffix('\n')?.parse().ok()
}

/// t-524: a real `yard slot run` caller is killed while its command runs.
/// Its guard sees the liveness pipe close, kills the command's group and
/// frees the slot, and a second `yard slot run`, waiting on the host's one
/// slot, takes it and runs.
#[test]
fn a_killed_slot_run_caller_frees_its_slot_to_the_next_build() {
    // No `{slot}` placeholders, so the guard makes no slot directory. It
    // still runs in the lane's worktree: it records itself under that
    // worktree's root before it claims the slot (repos.md section 3).
    let world = World::with("slot-caller-killed", |text| {
        text.replacen(
            "base_branch = \"main\"\n",
            "base_branch = \"main\"\njob_build_dir = \"worktree\"\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    let job = world.running_build(a);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let token = claimed_lane_token(&world, a, holder, "yard_lane_slot_caller");
    let host = world.config().service.host.clone();
    // A build job holds no build slot of its own; only its slot runs do.
    world.shared.slots(&host).free_key(&job);
    world.shared.slots(&host).set_cap(1);
    // The lane reaches yardd over the network API, as a lane on a worker
    // does: a test cannot be the lane's user on the socket.
    let listener = yard::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let console = yard::service::console::Console {
        config: world.config().clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(120),
    };
    std::thread::spawn(move || console.serve(listener));
    let worktrees = world.config().worktrees.clone();
    let lane = worktrees.join("example/widgets").join(a.to_string());
    std::fs::create_dir_all(&lane).unwrap();
    let init = hermetic::command("git")
        .args(["init", "-q"])
        .current_dir(&lane)
        .status()
        .unwrap();
    assert!(init.success());
    let slot_run = |script: &str| {
        hermetic::command(env!("CARGO_BIN_EXE_yard"))
            .current_dir(&lane)
            .env("YARD_URL", &url)
            .env("YARD_TOKEN", &token)
            .env("YARD_JOB", &job)
            .args(["slot", "run", "--", "sh", "-c", script])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    let held = || world.shared.slots(&host).numbers();

    // The first build's command, its group's leader, says its pid and runs on.
    let first_pid = world.dir.join("first.pid");
    let mut first = slot_run(&format!("echo $$ > {}; sleep 300", first_pid.display()));
    wait_until("the first build's command runs", || {
        pid_in(&first_pid).is_some()
    });
    let group = pid_in(&first_pid).unwrap();
    let first_key = held()
        .get(&1)
        .cloned()
        .expect("the first build holds slot 1");
    assert!(first_key.starts_with(&job), "{first_key}");
    assert!(
        worktrees.join(".guards").join(&first_key).exists(),
        "the first build's guard is not recorded under the worktrees root"
    );

    // The second waits for the one slot; its command says whether any
    // process of the first's group was left when it began, then waits to be
    // let go.
    let (second_ran, go) = (world.dir.join("second"), world.dir.join("go"));
    let mut second = slot_run(&format!(
        "if kill -0 -{group} 2>/dev/null; then echo left; else echo gone; fi > {ran}.tmp; \
         mv {ran}.tmp {ran}; while [ ! -e {go} ]; do sleep 0.05; done",
        ran = second_ran.display(),
        go = go.display(),
    ));
    wait_until("the second build waits for the slot", || {
        world.shared.slots(&host).queued() == 1
    });
    assert!(!second_ran.exists(), "the second ran while the first held");

    // The caller dies: SIGKILL, so nothing of its own frees the slot.
    first.kill().unwrap();
    first.wait().unwrap();

    wait_until("the second build's command runs", || second_ran.exists());
    assert_eq!(
        std::fs::read_to_string(&second_ran).unwrap(),
        "gone\n",
        "a process of the killed caller's group outlived its slot"
    );
    // SAFETY: signal 0 only asks whether any process of the group is left.
    assert_ne!(
        unsafe { libc::kill(-group, 0) },
        0,
        "the first's group is left"
    );
    let second_key = held()
        .get(&1)
        .cloned()
        .expect("the second build holds slot 1");
    assert_ne!(second_key, first_key, "slot 1 is still the first build's");
    assert_eq!(held().len(), 1);

    std::fs::write(&go, "").unwrap();
    wait_until("the second build ends", || {
        second.try_wait().unwrap().is_some()
    });
    assert_eq!(second.wait().unwrap().code(), Some(0));
    wait_until("the second build frees its slot", || held().is_empty());
}

#[test]
fn a_guard_frees_its_slot_with_the_lane_token_an_owner_stop_revoked() {
    let world = World::new("slot-free-revoked");
    let (a, key, token) = lane_with_slot_hold(&world);
    let host = world.config().service.host.clone();
    // The owner's stop revokes the lane's token, then kills the job; the
    // guard frees its slot once its command's group is gone.
    world
        .store
        .revoke_tokens(
            &yard::store::Revoke::Identity(&format!("lane:{a}")),
            "admin",
        )
        .unwrap();
    let args = ["slot", "free", key.as_str()];
    // The token no longer opens any other command...
    let refused = ask_as(&world, &["ticket", "list"], own() + 1, Some(&token));
    assert_eq!(refusal(refused), "unauthorized");
    assert!(world.shared.slots(&host).number(&key).is_some());
    // ...but a free of its own slot, over the socket and over the network.
    let freed = ask_as(&world, &args, own() + 1, Some(&token));
    assert!(matches!(freed, Response::Ok(_)), "{freed:?}");
    assert!(world.shared.slots(&host).number(&key).is_none());
    world
        .shared
        .slots(&host)
        .take(&key, Duration::ZERO, &Default::default())
        .unwrap();
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    let (_, freed) = world
        .server()
        .answer_bearer(&request, &token, "10.0.0.2:1", &mut || false);
    assert!(matches!(freed, Response::Ok(_)), "{freed:?}");
    assert!(world.shared.slots(&host).number(&key).is_none());
    // It frees only its own lane's slots.
    world
        .shared
        .slots(&host)
        .take(&key, Duration::ZERO, &Default::default())
        .unwrap();
    let other = world.ticket("b", TicketKind::Task);
    let other_token = "yard_lane_other_release";
    world
        .store
        .issue_token(
            &yard::store::NewToken {
                identity: format!("lane:{other}"),
                hash: yard::service::actor::hash(other_token),
                scope: json!({}),
                bind_uid: None,
                ticket: Some(other),
                claim_gen: Some(1),
                expires_at: None,
            },
            "admin",
        )
        .unwrap();
    let refused = ask_as(&world, &args, own() + 1, Some(other_token));
    assert!(refusal(refused).contains("not"), "another lane's token");
    assert!(world.shared.slots(&host).number(&key).is_some());
}

/// The peer end of a fake worker answers each `cache` call with `answer`,
/// on a thread of its own; the calls it saw come back through `seen`.
fn answer_cache_calls(
    shared: &Arc<Shared>,
    host: &str,
    peer: std::net::TcpStream,
    answer: serde_json::Value,
) -> std::sync::mpsc::Receiver<yard::worker::protocol::CacheCall> {
    use std::io::BufRead;
    use yard::worker::protocol::Message;
    let (seen, calls) = std::sync::mpsc::channel();
    let (shared, host) = (shared.clone(), host.to_string());
    std::thread::spawn(move || {
        let mut lines = std::io::BufReader::new(peer);
        let mut line = String::new();
        while lines.read_line(&mut line).is_ok_and(|read| read > 0) {
            if let Ok(Message::Cache { id, call }) = serde_json::from_str(&line) {
                let _ = seen.send(call);
                let reply = Message::Reply {
                    id,
                    ok: answer.clone(),
                };
                shared.workers.get(&host).unwrap().receive(reply);
            }
            line.clear();
        }
    });
    calls
}

/// A world whose service host runs through a worker, as `enforcing`'s does,
/// and the peer end of that worker's connection.
fn world_with_worker(name: &str) -> (World, std::net::TcpStream) {
    let world = World::with(name, |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        )
    });
    let host = world.config().service.host.clone();
    let repos: Vec<String> = world.config().repos.keys().cloned().collect();
    let repos: Vec<&str> = repos.iter().map(String::as_str).collect();
    let peer = fake_worker(&world.shared, &host, &repos);
    (world, peer)
}

#[test]
fn a_worker_hosts_cache_is_cleared_through_its_runner_while_no_build_of_the_repo_holds_a_slot() {
    let (world, peer) = world_with_worker("cache-clear-worker");
    let host = world.config().service.host.clone();
    assert!(world.config().remote(&host));
    let repo = world.config().repos.keys().next().unwrap().clone();
    let calls = answer_cache_calls(&world.shared, &host, peer, json!(true));
    // A build of the repo holds a slot: refused, and the worker is not asked.
    let need = yard::service::gate::Need {
        repo: repo.clone(),
        ..Default::default()
    };
    world
        .shared
        .slots(&host)
        .take("c1", Duration::ZERO, &need)
        .unwrap();
    let args = ["cache", "clear", "--repo", repo.as_str()];
    let refused = refusal(ask_as(&world, &args, own(), None));
    assert!(refused.contains("hold a slot"), "{refused}");
    assert!(calls.try_recv().is_err());
    // Once it is freed, the worker's runner is told to remove the cache.
    world.shared.slots(&host).free_key("c1");
    let cleared = world.ask(&args);
    assert_eq!(cleared.value["removed"], true, "{cleared:?}");
    assert_eq!(
        calls.recv_timeout(Duration::from_secs(10)).unwrap(),
        yard::worker::protocol::CacheCall::Clear { repo }
    );
}

#[test]
fn status_shows_each_slot_directory_a_workers_runner_reports() {
    let (world, peer) = world_with_worker("status-worker-slot-dirs");
    let host = world.config().service.host.clone();
    let reply = json!([{"repo": "example/widgets", "dir": "slot-2", "gb": 12.5}]);
    answer_cache_calls(&world.shared, &host, peer, reply);
    let status = world.ask(&["status"]);
    let dirs = &status.value["hosts"][0]["slot_dirs"];
    assert_eq!(
        dirs,
        &json!([{"repo": "example/widgets", "dir": "slot-2", "slot_dir_gb": 12.5}]),
        "{}",
        status.value
    );
    assert!(
        status.text.contains("example/widgets slot-2 12.5 GB"),
        "{}",
        status.text
    );
}

#[test]
fn status_does_not_wait_for_a_worker_that_does_not_answer_for_its_slot_directories() {
    // The peer end is held and never read: the worker's runner is stuck.
    let (world, _peer) = world_with_worker("status-worker-silent");
    // Each status returns with no slot directories though the read never
    // ends: a status that waited on the worker would not return. No clock is
    // read; the second status finds the first's read still going and takes
    // what is known.
    let status = world.ask(&["status"]);
    assert_eq!(status.value["hosts"][0]["slot_dirs"], json!([]));
    let status = world.ask(&["status"]);
    assert_eq!(status.value["hosts"][0]["slot_dirs"], json!([]));
}

#[test]
fn a_service_stop_keeps_the_usage_of_the_jobs_it_ends() {
    let world = World::new("stop-usage");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.use_usage(full_usage());
    yard::service::stop_jobs(&world.store, "lane-host", &world.shared, &*jobs, a, None).unwrap();
    assert!(jobs.stopped().contains(&key));
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert_eq!(ended.usage, full_usage());
}

#[test]
fn a_record_that_cannot_be_read_after_a_stop_leaves_the_job_to_be_read_again() {
    let mut world = World::new("stop-unreadable");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.use_usage(full_usage());
    jobs.fail_next_result();
    yard::service::stop_jobs(&world.store, "lane-host", &world.shared, &*jobs, a, None).unwrap();
    drop(jobs);
    // The worker dropped before it gave the record: the job is not ended with
    // unknown usage, and the dispatcher reads it again.
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
    assert!(world.shared.lock().unstopped.values().any(|t| *t == a));

    world.tick();
    world.assert_stopped(a, &key);
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.usage, full_usage());

    // The same at a restart.
    let b = world.ticket("b", TicketKind::Task);
    let key = world.running_build(b);
    world
        .store
        .append_event(
            b,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_result();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    assert!(jobs.stopped().contains(&key));
    assert_eq!(world.store.unfinished_jobs(b).unwrap().len(), 1);
    assert!(shared.lock().unstopped.values().any(|t| *t == b));
}

#[test]
fn a_restart_stops_and_ends_an_unfinished_row_the_runner_cannot_find() {
    let world = World::new("recover-stop");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let build = world.store.new_job(run, a, JobKind::Build).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();

    let shared = Shared::new(1);
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();

    // The supervisor may yet arrive, so the runner is told to stop the key
    // before anything is admitted; the row is ended and holds no slot.
    assert_eq!(jobs.stopped(), std::slice::from_ref(&build.key));
    assert_eq!(shared.slots("lane-host").in_use(), 0);
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert!(ended.log.unwrap().starts_with("not started"));
}

impl World {
    /// A build of `ticket` on this host that a pass started and no pass
    /// waits on now: unfinished, running in the runner, holding a slot.
    fn running_build(&self, ticket: TicketId) -> String {
        self.running_job(ticket, JobKind::Build)
    }

    /// A check of `ticket` running as `running_build`'s build does: a check
    /// is the job that holds a build slot.
    fn running_check(&self, ticket: TicketId) -> String {
        self.running_job(ticket, JobKind::Check)
    }

    fn running_job(&self, ticket: TicketId, kind: JobKind) -> String {
        let run = self.store.start_run(ticket, "lane-host").unwrap();
        let build = self.store.new_job(run, ticket, kind).unwrap();
        let spec = JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket,
            ticket_kind: TicketKind::Task,
            kind,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
        };
        let jobs = self.lanes.jobs.lock().unwrap();
        let handle = jobs.start(&build.key, &spec).unwrap();
        self.shared
            .slots("lane-host")
            .reserve(&build.key, Some(&handle));
        build.key
    }

    /// The build under `key` was stopped and ended, and holds no slot.
    fn assert_stopped(&self, ticket: TicketId, key: &str) {
        assert_eq!(self.shared.slots("lane-host").in_use(), 0);
        assert!(
            self.lanes
                .jobs
                .lock()
                .unwrap()
                .stopped()
                .contains(&key.to_string())
        );
        assert_eq!(self.store.unfinished_jobs(ticket).unwrap(), []);
    }
}

#[test]
fn a_pass_failed_park_stops_the_ticket_s_running_build_and_frees_its_slot() {
    let mut world = World::new("park-frees");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    world.lanes.errors.store(MAX_ERRORS, Ordering::SeqCst);
    for _ in 0..MAX_ERRORS {
        assert_eq!(world.tick(), [a]);
        world.clock.advance(WAIT);
    }
    assert_eq!(world.last_event(a), "parked");
    world.assert_stopped(a, &key);
}

#[test]
fn a_stop_that_fails_after_a_park_is_tried_again_on_the_next_tick() {
    let mut world = World::new("park-stop-retry");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    world.lanes.jobs.lock().unwrap().fail_next_stop();
    world.lanes.errors.store(MAX_ERRORS, Ordering::SeqCst);
    for _ in 0..MAX_ERRORS {
        assert_eq!(world.tick(), [a]);
        world.clock.advance(WAIT);
    }
    assert_eq!(world.last_event(a), "parked");
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);

    assert_eq!(world.tick(), []);
    world.assert_stopped(a, &key);
    assert!(world.shared.lock().unstopped.is_empty());
}

#[test]
fn a_stop_that_fails_before_listing_the_jobs_is_tried_again_on_the_next_tick() {
    let mut world = World::new("park-listing-retry");
    let a = world.ticket("a", TicketKind::Task);
    let key = world.running_build(a);
    world.lanes.stop_errors.store(1, Ordering::SeqCst);
    world.lanes.errors.store(MAX_ERRORS, Ordering::SeqCst);
    for _ in 0..MAX_ERRORS {
        assert_eq!(world.tick(), [a]);
        world.clock.advance(WAIT);
    }
    assert_eq!(world.last_event(a), "parked");
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);
    assert!(world.shared.lock().unlisted.contains(&a));

    assert_eq!(world.tick(), []);
    world.assert_stopped(a, &key);
    assert!(world.shared.lock().unlisted.is_empty());
}

#[test]
fn the_spend_brake_at_launch_stops_the_ticket_s_running_build_and_frees_its_slot() {
    let mut world = World::new("brake-frees");
    let spent = |id: TicketId, cost_usd: f64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job_using(
                job.id,
                JobState::Succeeded,
                "log",
                Some(100),
                &paid(cost_usd),
            )
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 1.0);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, FACTOR + 0.5);
    let key = world.running_build(costly);

    assert_eq!(world.tick(), []);
    assert_eq!(world.last_event(costly), "spend.stopped");
    world.assert_stopped(costly, &key);
    assert!(!world.shared.lock().running.contains(&costly));
}

#[test]
fn a_restart_stops_and_ends_a_parked_ticket_s_build_instead_of_reserving_it() {
    let world = World::new("recover-parked");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = world.running_build(a);
    world
        .store
        .append_event(
            a,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();

    // yardd restarts: its slots are empty, the row and the job are not.
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    assert!(jobs.find(&key).unwrap().is_some());
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    assert_eq!(shared.slots("lane-host").in_use(), 0);
    assert!(jobs.stopped().contains(&key));
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
}

/// yardd restarts with `ticket`'s unfinished check on this host whose stop
/// fails: startup completes, the check keeps its slot and its ticket is
/// unstopped; the next tick stops it, ends it and frees the slot.
fn a_failed_stop_at_restart_is_tried_again_on_the_next_tick(mut world: World, ticket: TicketId) {
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let build = world.store.new_job(run, ticket, JobKind::Check).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_stop();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &world.shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    assert!(jobs.stopped().is_empty());
    drop(jobs);
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);
    assert!(world.shared.lock().unstopped.values().any(|t| *t == ticket));
    assert_eq!(world.store.unfinished_jobs(ticket).unwrap().len(), 1);

    world.tick();
    world.assert_stopped(ticket, &build.key);
    assert!(world.shared.lock().unstopped.is_empty());
}

#[test]
fn a_restart_whose_stop_of_a_stopped_ticket_s_job_fails_carries_on() {
    let world = World::new("recover-stop-fails");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(
            a,
            "parked",
            &json!({"step": "build", "reason": "pass_failed", "seen": "", "logs": []}),
        )
        .unwrap();
    a_failed_stop_at_restart_is_tried_again_on_the_next_tick(world, a);
}

#[test]
fn a_restart_whose_stop_of_a_job_the_runner_cannot_find_fails_carries_on() {
    let world = World::new("recover-lost-stop-fails");
    let a = world.ticket("a", TicketKind::Task);
    a_failed_stop_at_restart_is_tried_again_on_the_next_tick(world, a);
}

/// A restart reserved a slot for a check whose stop failed; the next
/// reservation (a worker host retries it) stops it, which frees that slot.
#[test]
fn a_retried_reservation_frees_the_slot_a_failed_stop_kept() {
    let world = World::new("recover-retry-frees");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let build = world.store.new_job(run, a, JobKind::Check).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_stop();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &world.shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);

    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &world.shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    assert!(jobs.stopped().contains(&build.key));
    assert_eq!(world.shared.slots("lane-host").in_use(), 0);
    assert!(world.shared.lock().unstopped.is_empty());
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
}

/// A tick stops again only the job whose stop failed, not the ticket's
/// other jobs, and not while the host's worker has yet to register.
#[test]
fn a_tick_stops_again_only_the_job_whose_stop_failed() {
    let mut world = World::new("unstopped-one-job");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let healthy = world.running_check(a);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let lost = world.store.new_job(run, a, JobKind::Check).unwrap();
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        jobs.fail_next_stop();
        yard::service::reserve_unfinished(
            &world.store,
            world.config(),
            "lane-host",
            &world.shared,
            &*jobs,
            None,
            Some(&[]),
        )
        .unwrap();
    }
    assert_eq!(world.shared.slots("lane-host").in_use(), 2);
    world.shared.lock().paused = true;
    world.shared.lock().awaiting.insert("lane-host".to_string());

    world.tick();
    assert!(world.lanes.jobs.lock().unwrap().stopped().is_empty());
    assert_eq!(world.shared.slots("lane-host").in_use(), 2);

    world.shared.lock().awaiting.clear();
    world.tick();
    let stopped = world.lanes.jobs.lock().unwrap().stopped();
    assert!(stopped.contains(&lost.key));
    assert!(!stopped.contains(&healthy));
    assert_eq!(world.shared.slots("lane-host").in_use(), 1);
    assert!(world.shared.lock().unstopped.is_empty());
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
}

#[test]
fn the_spend_brake_stops_a_ticket_between_its_jobs() {
    let mut world = World::new("brake-jobs");
    let spent = |id: TicketId, cost_usd: f64| {
        let run = world.store.start_run(id, "lane-host").unwrap();
        let job = world.store.new_job(run, id, JobKind::Build).unwrap();
        world
            .store
            .finish_job_using(
                job.id,
                JobState::Succeeded,
                "log",
                Some(100),
                &paid(cost_usd),
            )
            .unwrap();
        world.store.end_run(run, "done").unwrap();
    };
    for title in ["m1", "m2", "m3"] {
        let merged = world.ticket(title, TicketKind::Task);
        spent(merged, 1.0);
        let merge = json!({"pr": 1, "commit": "m"});
        world
            .store
            .append_event(merged, "merge.done", &merge)
            .unwrap();
        world.store.close_ticket(merged).unwrap();
    }
    // Under the brake at launch; the question pass's $1, the first job, puts
    // it over.
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, FACTOR - 0.5);
    world.lanes.jobs.lock().unwrap().use_usage(paid(1.0));

    assert_eq!(world.tick(), [costly]);
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["cost_usd"], FACTOR + 0.5);
    assert!(events.iter().any(|event| event.name == "questions.done"));
    assert!(!events.iter().any(|event| event.name == "build.done"));
    // The build the conductor recorded is ended as not started, so nothing
    // unfinished is left behind the stop.
    assert_eq!(world.store.unfinished_jobs(costly).unwrap(), []);
    let build = world.store.jobs(costly).unwrap().pop().unwrap();
    assert_eq!(
        (build.kind, build.state),
        (JobKind::Build, Some(JobState::Failed))
    );
    assert!(build.log.unwrap().starts_with("not started"));
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
}

#[test]
fn a_wait_through_the_socket_returns_a_post_written_after_it_began() {
    let world = World::new("board-wait");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    let path = world.config_path.clone();

    let waiter = {
        let path = path.clone();
        std::thread::spawn(move || {
            cli::run(&cli(
                &path,
                &["wait", "--for", "owner", "--after", "0", "--timeout", "30"],
            ))
        })
    };
    wait_until("the wait has begun", || {
        world.shared.waits.load(Ordering::SeqCst) == 1
    });

    let body = world.dir.join("question.md");
    std::fs::write(&body, question("Which tier?")).unwrap();
    let posted = cli::run(&cli(
        &path,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--text-file",
            body.to_str().unwrap(),
        ],
    ))
    .unwrap();
    assert_eq!(posted.text, "1");

    let got = waiter.join().unwrap().unwrap();
    assert_eq!(
        got.text,
        format!(
            "1\t1000000\tsurveyor\towner\tquestion\t-\t-\t{}\nseen: 1 1",
            question("Which tier?")
        )
    );
    assert_eq!(got.code, 0);
    wait_until("the wait has ended", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn a_card_posted_through_the_socket_goes_as_its_text_and_is_stored() {
    let world = World::new("board-card");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    let path = world.config_path.clone();
    let card = world.dir.join("card.json");
    std::fs::write(
        &card,
        r#"{"fields": [{"key": "ok", "type": "check", "label": "Restart the box"}],
            "buttons": [{"id": "go", "label": "Go", "says": "Go ahead"}],
            "values": {"ok": true}}"#,
    )
    .unwrap();
    let posted = cli::run(&cli(
        &path,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--text",
            &question("Restart?"),
            "--card",
            card.to_str().unwrap(),
        ],
    ))
    .unwrap();
    let stored = world.store.post(posted.text.parse().unwrap()).unwrap();
    assert_eq!(stored.card.unwrap()["v"], 1);
    assert_eq!(
        stored.card_text.as_deref(),
        Some("Restart the box: yes\n[Go]")
    );
}

#[test]
fn a_wait_with_a_timeout_too_long_to_count_gets_an_error_response_through_the_socket() {
    let world = World::new("board-cap");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    let refused = cli::run(&cli(
        &world.config_path,
        &[
            "wait",
            "--for",
            "owner",
            "--after",
            "0",
            "--timeout",
            "18446744073709551615",
        ],
    ));
    let message = refused.unwrap_err().to_string();
    assert!(message.contains("too long"), "{message}");
    wait_until("the wait has stopped", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn a_waiting_client_that_disconnects_leaves_nothing_running_in_yardd() {
    let world = World::new("board-gone");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    let request = Request {
        command: cli(
            &world.config_path,
            &["wait", "--for", "owner", "--after", "0"],
        )
        .command,
        stdin: String::new(),
        token: None,
    };
    let mut client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    std::io::Write::write_all(
        &mut client,
        format!("{}\n", serde_json::to_string(&request).unwrap()).as_bytes(),
    )
    .unwrap();
    wait_until("the wait has begun", || {
        world.shared.waits.load(Ordering::SeqCst) == 1
    });
    drop(client);
    wait_until("the wait has stopped", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn the_board_commands_work_direct_and_refuse_what_the_contract_refuses() {
    let world = World::new("board-direct");
    let path = &world.config_path;
    let ticket = world.ticket("one", TicketKind::Task);
    let t = ticket.to_string();

    let made = cli::run(&cli(
        path,
        &[
            "--direct",
            "post",
            "--from",
            "owner",
            "--to",
            "all",
            "--kind",
            "question",
            "--ticket",
            &t,
            "--text",
            &question("Tier?"),
        ],
    ))
    .unwrap();
    assert_eq!(made.text, "1");
    let answer = cli::run(&cli(
        path,
        &[
            "--direct",
            "post",
            "--from",
            "owner",
            "--to",
            "all",
            "--kind",
            "answer",
            "--reply-to",
            "1",
            "--text",
            "normal",
        ],
    ))
    .unwrap();
    assert_eq!(answer.value["reply_to"], 1);

    let flywheel = cli::run(&cli(path, &["--direct", "read", "--for", "flywheel"])).unwrap();
    // `--direct` reads the system clock, so the time is not checked here.
    assert!(
        flywheel
            .text
            .lines()
            .next()
            .is_some_and(|line| line.ends_with(&format!(
                "\towner\tall\tquestion\t{t}\t-\t{}",
                question("Tier?")
            ))),
        "{}",
        flywheel.text
    );
    let open = cli::run(&cli(
        path,
        &["--direct", "read", "--for", "all", "--open-questions"],
    ))
    .unwrap();
    assert_eq!(open.text, "", "the answer closed question 1");
    let body = cli::run(&cli(path, &["--direct", "read", "--id", "2"])).unwrap();
    assert_eq!(body.text, "normal");

    // clap refuses these before anything is sent.
    for args in [
        vec!["--direct", "read", "--id", "1", "--for", "owner"],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "shout", "--text",
            "x",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "note",
        ],
    ] {
        assert!(
            Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).is_err(),
            "{args:?} parsed"
        );
    }
    // The command refuses these, and writes nothing.
    for args in [
        vec![
            "--direct",
            "read",
            "--for",
            "owner",
            "--open-questions",
            "--kind",
            "note",
        ],
        vec![
            "--direct", "post", "--from", "all", "--to", "owner", "--kind", "note", "--text", "x",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "note", "--text",
            "  ",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "note", "--text",
            "x", "--ticket", "t-99",
        ],
        vec![
            "--direct",
            "post",
            "--from",
            "owner",
            "--to",
            "owner",
            "--kind",
            "answer",
            "--reply-to",
            "2",
            "--text",
            "x",
        ],
        vec![
            "--direct", "post", "--from", "owner", "--to", "owner", "--kind", "answer", "--text",
            "x",
        ],
        vec!["--direct", "read", "--id", "77"],
    ] {
        assert!(
            cli::run(&cli(path, &args)).is_err(),
            "{args:?} was accepted"
        );
    }
    let everyone = cli::run(&cli(path, &["--direct", "read", "--for", "all"])).unwrap();
    // The question and its answer: the refused posts wrote nothing.
    assert_eq!(everyone.text.lines().count(), 2);
}

#[test]
fn a_topic_is_replied_to_read_listed_and_closed_through_the_cli() {
    let world = World::new("board-topics");
    let path = &world.config_path;
    let t = world.ticket("one", TicketKind::Task).to_string();
    let yard = |args: &[&str]| {
        let mut all = vec!["--direct"];
        all.extend(args);
        cli::run(&cli(path, &all))
    };
    let root = yard(&[
        "post",
        "--from",
        "surveyor",
        "--to",
        "owner",
        "--kind",
        "question",
        "--ticket",
        &t,
        "--text",
        &question("Tier?"),
    ])
    .unwrap();
    assert_eq!(root.text, "1");
    let open = yard(&["read", "--for", "owner", "--open-questions"]).unwrap();
    assert!(
        open.text.starts_with("1\t")
            && open.text.ends_with(&format!(
                "\tsurveyor\towner\tquestion\t{t}\t-\t{}",
                question("Tier?")
            )),
        "--open-questions keeps its eight fields: {}",
        open.text
    );
    let reply = yard(&[
        "post",
        "--from",
        "owner",
        "--kind",
        "reply",
        "--reply-to",
        "1",
        "--text",
        "why?",
    ])
    .unwrap();
    assert_eq!(reply.value["addressee"], "surveyor");
    assert!(
        yard(&[
            "post",
            "--from",
            "flywheel",
            "--kind",
            "reply",
            "--reply-to",
            "1",
            "--text",
            "x",
        ])
        .is_err()
    );

    let topic = yard(&["read", "--topic", "2"]).unwrap();
    let lines: Vec<&str> = topic.text.lines().collect();
    // The owner owes the unanswered question through its own replies, and
    // surveyor the reply to the owner's.
    assert_eq!(lines[0], "topic\t1\topen\towner,surveyor");
    assert!(lines[1].starts_with("1\t") && lines[2].starts_with("2\t"));
    assert_eq!(lines[3], "seen: 2");
    assert_eq!(lines.len(), 4);

    let listed = yard(&["read", "--for", "owner", "--open-topics"]).unwrap();
    assert_eq!(
        listed.text,
        format!(
            "1\tquestion\t{t}\tsurveyor\towner,surveyor\t{}",
            question("Tier?")
        )
    );

    let closed = yard(&["close", "1", "--by", "owner", "--text", "settled"]).unwrap();
    assert_eq!(closed.text, "3");
    assert_eq!(closed.value["kind"], "closed");
    let topic = yard(&["read", "--topic", "1"]).unwrap();
    assert!(
        topic.text.starts_with("topic\t1\tclosed\t-\n"),
        "{}",
        topic.text
    );
    let again = yard(&["close", "1", "--by", "surveyor"]).unwrap_err();
    assert_eq!(again.to_string(), "topic 1 is closed");
    assert_eq!(
        yard(&["read", "--for", "owner", "--open-topics"])
            .unwrap()
            .text,
        ""
    );

    // clap refuses these before anything is sent.
    for args in [
        vec!["--direct", "read", "--topic", "1", "--for", "owner"],
        vec![
            "--direct",
            "read",
            "--for",
            "owner",
            "--open-topics",
            "--open-questions",
        ],
        vec!["--direct", "close", "1"],
    ] {
        assert!(
            Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).is_err(),
            "{args:?} parsed"
        );
    }
}

/// Send `args` as a peer running as `peer`, with `token`.
fn ask_as(world: &World, args: &[&str], peer: u32, token: Option<&str>) -> Response {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: token.map(str::to_string),
    };
    world.server().answer_from(&request, peer)
}

fn issued(response: Response) -> String {
    match response {
        Response::Ok(output) => output.value["token"].as_str().unwrap().to_string(),
        Response::Error(error) => panic!("{error}"),
    }
}

fn refusal(response: Response) -> String {
    match response {
        Response::Error(error) => error,
        Response::Ok(output) => panic!("{output:?}"),
    }
}

fn own() -> u32 {
    yard::service::actor::own_uid()
}

#[test]
fn an_issued_token_is_printed_once_and_only_its_hash_is_stored() {
    let world = World::new("token-hash");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    assert!(token.starts_with("yard_worker_"), "{token}");
    let hash = yard::service::actor::hash(&token);
    let row = world.store.token_by_hash(&hash).unwrap().unwrap();
    assert_eq!(row.identity, "worker:mac");
    assert_eq!(world.store.audit_rows().unwrap().len(), 1);
    let mut bytes = Vec::new();
    for suffix in ["", "-wal"] {
        let path = format!("{}{suffix}", world.config().database.display());
        bytes.extend(std::fs::read(path).unwrap_or_default());
    }
    let contains = |needle: &[u8]| bytes.windows(needle.len()).any(|window| window == needle);
    assert!(contains(hash.as_bytes()));
    assert!(!contains(token.as_bytes()));
    // The list never shows a hash.
    let list = ask_as(&world, &["token", "list"], own(), None);
    let Response::Ok(list) = list else { panic!() };
    assert!(!list.value.to_string().contains(&hash));
}

#[test]
fn a_revoked_token_is_refused_on_the_next_request() {
    let world = World::new("token-revoke");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    let rotated = issued(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&token),
    ));
    // The new token's first use completes the rotate and revokes the old one.
    let error = refusal(ask_as(
        &world,
        &["token", "list"],
        own() + 1,
        Some(&rotated),
    ));
    assert_eq!(error, "only admin manages tokens");
    let id = world.store.live_tokens().unwrap()[0].id.to_string();
    ask_as(&world, &["token", "revoke", &id], own(), None);
    let error = refusal(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&rotated),
    ));
    assert_eq!(error, "unauthorized");
    let error = refusal(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&token),
    ));
    assert_eq!(error, "unauthorized");
}

#[test]
fn a_role_token_from_another_uid_is_refused() {
    let world = World::new("token-bind");
    let role = (own() + 1).to_string();
    let args = [
        "token",
        "issue",
        "--identity",
        "role:surveyor",
        "--bind-uid",
        &role,
    ];
    let token = issued(ask_as(&world, &args, own(), None));
    assert!(token.starts_with("yard_role_"));
    let error = refusal(ask_as(
        &world,
        &["token", "rotate"],
        own() + 2,
        Some(&token),
    ));
    assert_eq!(error, "unauthorized");
    let rotated = issued(ask_as(
        &world,
        &["token", "rotate"],
        own() + 1,
        Some(&token),
    ));
    let live = world.store.live_tokens().unwrap();
    assert_eq!(
        live.len(),
        2,
        "the old token stays live until the new one is used"
    );
    let new = &live[1];
    assert_eq!(new.replaces, Some(live[0].id));
    assert_eq!(new.bind_uid, Some(own() + 1));
    assert_eq!(new.identity, "role:surveyor");
    assert!(rotated.starts_with("yard_role_"));
}

#[test]
fn a_rotate_whose_reply_is_lost_leaves_the_old_token_live() {
    let world = World::new("token-lost-reply");
    let old = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    // The reply is lost: the caller never sees this token.
    let lost = issued(ask_as(&world, &["token", "rotate"], own() + 1, Some(&old)));
    // The old token still works, and a second rotate replaces the unused one.
    let new = issued(ask_as(&world, &["token", "rotate"], own() + 1, Some(&old)));
    let error = refusal(ask_as(&world, &["token", "rotate"], own() + 1, Some(&lost)));
    assert_eq!(error, "unauthorized");
    // The new token's first use revokes the old one.
    issued(ask_as(&world, &["token", "rotate"], own() + 1, Some(&new)));
    let error = refusal(ask_as(&world, &["token", "rotate"], own() + 1, Some(&old)));
    assert_eq!(error, "unauthorized");
}

#[test]
fn two_concurrent_rotates_of_one_token_leave_one_unused_replacement() {
    let world = World::new("token-race");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:review"],
        own(),
        None,
    ));
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "token", "rotate"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: Some(token),
    };
    let servers = [world.server(), world.server()];
    let responses: Vec<Response> = std::thread::scope(|scope| {
        let rotates: Vec<_> = servers
            .iter()
            .map(|server| scope.spawn(|| server.answer_from(&request, own() + 1)))
            .collect();
        rotates
            .into_iter()
            .map(|rotate| rotate.join().unwrap())
            .collect()
    });
    // Both succeed; the later one revokes the earlier one's unused token, so
    // the old token and one replacement are live.
    let live = world.store.live_tokens().unwrap();
    assert_eq!(live.len(), 2, "{responses:?}");
    assert_eq!(live[1].replaces, Some(live[0].id));
    assert_eq!(live[1].scope, json!({"review": true}));
    let accepted = responses
        .into_iter()
        .map(issued)
        .filter(|token| {
            let hash = yard::service::actor::hash(token);
            world.store.token_by_hash(&hash).unwrap().unwrap().id == live[1].id
        })
        .count();
    assert_eq!(accepted, 1);
}

#[test]
fn a_lane_token_cannot_edit_a_ticket_under_any_enforce_value() {
    for enforce in ["off", "warn"] {
        let world = enforcing(&format!("edit-lane-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let lane = lane_token(&world, a);
        let args = ["ticket", "edit", "t-1", "--at", "1", "--title", "Changed"];
        let error = refusal(ask_as(&world, &args, own() + 3, Some(&lane)));
        assert!(error.contains("edit a ticket"), "{enforce}: {error}");
        assert_eq!(world.store.ticket(a).unwrap().title, "a", "{enforce}");
        assert_eq!(world.store.ticket(a).unwrap().revision, 1, "{enforce}");
    }
}

#[test]
fn token_management_is_admin_only_even_with_enforcement_off() {
    let world = World::new("token-admin");
    let lane = "yard_lane_secret";
    world
        .store
        .issue_token(
            &yard::store::NewToken {
                identity: "lane:t-1".to_string(),
                hash: yard::service::actor::hash(lane),
                scope: json!({}),
                bind_uid: None,
                ticket: None,
                claim_gen: None,
                expires_at: None,
            },
            "admin",
        )
        .unwrap();
    for args in [
        &["token", "issue", "--identity", "worker:mac"][..],
        &["token", "list"],
        &["token", "revoke", "--all"],
    ] {
        let error = refusal(ask_as(&world, args, own() + 1, Some(lane)));
        assert!(error.contains("only admin"), "{error}");
    }
    let error = refusal(ask_as(&world, &["token", "rotate"], own() + 1, Some(lane)));
    assert!(error.contains("lane token"), "{error}");
    let error = refusal(ask_as(&world, &["token", "rotate"], own(), None));
    assert!(error.contains("none was sent"), "{error}");
    for name in [
        "lane:t-1",
        "owner",
        "admin",
        "roles",
        "surveyor",
        "role:coordinator",
    ] {
        let error = refusal(ask_as(
            &world,
            &["token", "issue", "--identity", name],
            own(),
            None,
        ));
        assert!(error.contains("cannot hold a token"), "{error}");
    }
}

#[test]
fn under_off_a_bad_token_on_an_existing_command_runs_as_before() {
    let world = World::new("token-off");
    world.ticket("a", TicketKind::Task);
    for peer in [own(), own() + 1] {
        match ask_as(&world, &["ticket", "list"], peer, Some("yard_role_unknown")) {
            Response::Ok(output) => assert_eq!(output.value.as_array().unwrap().len(), 1),
            Response::Error(error) => panic!("{error}"),
        }
    }
    let error = refusal(ask_as(
        &world,
        &["token", "list"],
        own(),
        Some("yard_role_unknown"),
    ));
    assert_eq!(error, "unauthorized");
}

#[test]
fn a_role_token_needs_a_bound_uid() {
    let world = World::new("token-role-unbound");
    let error = refusal(ask_as(
        &world,
        &["token", "issue", "--identity", "role:surveyor"],
        own(),
        None,
    ));
    assert!(error.contains("--bind-uid"), "{error}");
    assert!(world.store.live_tokens().unwrap().is_empty());
    issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
}

#[test]
fn listing_and_revoking_tokens_leave_audit_rows_and_skip_expired_ones() {
    let world = World::new("token-list-audit");
    issued(ask_as(
        &world,
        &[
            "token",
            "issue",
            "--identity",
            "worker:mac",
            "--expires-days",
            "0",
        ],
        own(),
        None,
    ));
    ask_as(&world, &["token", "list"], own(), None);
    let revoked = ask_as(&world, &["token", "revoke", "--all"], own(), None);
    let Response::Ok(revoked) = revoked else {
        panic!()
    };
    assert_eq!(revoked.text, "revoked 0");
    let actions: Vec<String> = world
        .store
        .audit_rows()
        .unwrap()
        .into_iter()
        .map(|(_, action, _)| action)
        .collect();
    assert_eq!(actions, ["token.issue", "token.list"]);
}

#[test]
fn a_busy_database_does_not_stop_an_existing_command_with_a_valid_token() {
    let world = World::new("token-busy");
    let token = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:mac"],
        own(),
        None,
    ));
    let lock = rusqlite::Connection::open(&world.config().database).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    // `resume` writes nothing to the store; `pause` writes its action post,
    // which a held write lock rightly delays.
    let response = ask_as(&world, &["resume"], own() + 1, Some(&token));
    lock.execute_batch("ROLLBACK").unwrap();
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
}

/// Hold a live connection as `host`'s worker in `shared`, its `capacity`
/// listing `repos`, as a worker that registered would. The peer end is
/// returned: dropping it ends nothing, as no reader runs.
pub fn fake_worker(shared: &Shared, host: &str, repos: &[&str]) -> std::net::TcpStream {
    fake_worker_with_lanes(shared, host, repos, None)
}

/// [`fake_worker`] whose `capacity` allows `lanes` lanes.
pub fn fake_worker_with_lanes(
    shared: &Shared,
    host: &str,
    repos: &[&str],
    lanes: Option<u32>,
) -> std::net::TcpStream {
    fake_worker_with(shared, host, repos, lanes, false)
}

/// [`fake_worker_with_lanes`] whose `capacity` also says whether the host
/// takes only marked tickets.
pub fn fake_worker_with(
    shared: &Shared,
    host: &str,
    repos: &[&str],
    lanes: Option<u32>,
    only_marked: bool,
) -> std::net::TcpStream {
    fake_worker_jobs(shared, host, repos, lanes, None, only_marked)
}

/// [`fake_worker_with`] whose `capacity` also gives a job ceiling.
pub fn fake_worker_jobs(
    shared: &Shared,
    host: &str,
    repos: &[&str],
    lanes: Option<u32>,
    jobs: Option<u32>,
    only_marked: bool,
) -> std::net::TcpStream {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let (stream, _) = tcp.accept().unwrap();
    let connection = Arc::new(Connection::new(host, stream));
    connection.receive(Message::Capacity {
        lanes,
        builds: None,
        jobs,
        repos: repos.iter().map(ToString::to_string).collect(),
        only_marked,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    assert!(shared.workers.insert(connection));
    peer
}

/// A world under `enforce = "on"`, which loads only with the service host's
/// jobs in a worker. The fake lanes run its passes; a fake worker holds the
/// host's connection.
fn enforcing(name: &str, enforce: &str) -> World {
    let world = World::with(name, |text| {
        let text = text.replacen("enforce = \"off\"", &format!("enforce = \"{enforce}\""), 1);
        assert!(text.contains(&format!("enforce = \"{enforce}\"")));
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
        .replacen(
            "[service]\n",
            "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
            1,
        )
    });
    connect_worker(world)
}

/// Connects the service host's worker, so passes launch there; its jobs run
/// in the fake runner. Admission refuses a worker host with none, and one
/// whose worker does not list the ticket's repo: this one lists every repo
/// in the config.
fn connect_worker(world: World) -> World {
    let host = world.config().service.host.clone();
    let repos: Vec<String> = world.config().repos.keys().cloned().collect();
    let repos: Vec<&str> = repos.iter().map(String::as_str).collect();
    std::mem::forget(fake_worker(&world.shared, &host, &repos));
    world
}

/// The uid the role tokens of these tests are bound to.
fn role_uid() -> u32 {
    own() + 1
}

/// A role token for `role`, issued by admin and bound to [`role_uid`].
fn role_token(world: &World, role: &str) -> String {
    let uid = role_uid().to_string();
    let identity = format!("role:{role}");
    let args = [
        "token",
        "issue",
        "--identity",
        &identity,
        "--bind-uid",
        &uid,
    ];
    issued(ask_as(world, &args, own(), None))
}

/// A lane token for `ticket`, as yardd will mint at launch.
fn lane_token(world: &World, ticket: TicketId) -> String {
    let token = format!("yard_lane_{ticket}");
    let new = yard::store::NewToken {
        identity: format!("lane:{ticket}"),
        hash: yard::service::actor::hash(&token),
        scope: json!({}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
    token
}

fn park(world: &World, ticket: TicketId, reason: &str) {
    let payload = json!({"step": "wait_ci", "reason": reason, "seen": "", "logs": []});
    world
        .store
        .append_event(ticket, "parked", &payload)
        .unwrap();
}

fn last_by(world: &World, ticket: TicketId) -> (String, String) {
    let events = world.store.events(ticket).unwrap();
    let last = events.last().unwrap();
    let by = last.payload["by"].as_str().unwrap_or_default().to_string();
    (last.name.clone(), by)
}

#[test]
fn under_on_a_request_without_a_valid_token_from_another_uid_is_refused() {
    let world = enforcing("on-no-token", "on");
    world.ticket("a", TicketKind::Task);
    let error = refusal(ask_as(&world, &["ticket", "list"], own() + 1, None));
    assert!(error.contains("no valid token"), "{error}");
    let bad = ask_as(&world, &["ticket", "list"], own() + 1, Some("yard_role_x"));
    assert_eq!(refusal(bad), "unauthorized");
    // A role token from a uid it is not bound to is no token.
    let surveyor = role_token(&world, "surveyor");
    let elsewhere = ask_as(&world, &["ticket", "list"], own() + 2, Some(&surveyor));
    assert_eq!(refusal(elsewhere), "unauthorized");
    // Admin needs none, and a role's own token works.
    assert!(matches!(
        ask_as(&world, &["ticket", "list"], own(), None),
        Response::Ok(_)
    ));
    let listed = ask_as(&world, &["ticket", "list"], role_uid(), Some(&surveyor));
    assert!(matches!(listed, Response::Ok(_)), "{listed:?}");
}

#[test]
fn under_off_and_warn_what_the_table_refuses_still_runs() {
    for enforce in ["off", "warn"] {
        let world = enforcing(&format!("lenient-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        // No token, a name that is not the caller's, and a role the table
        // gives no `ticket tier`: all logged, none applied.
        let args = ["ticket", "tier", "t-1", "deep", "--by", "surveyor"];
        let response = ask_as(&world, &args, own() + 1, None);
        assert!(matches!(response, Response::Ok(_)), "{response:?}");
        assert_eq!(last_by(&world, a), ("tier.set".into(), "surveyor".into()));
        // With no --by the record names the actor.
        let response = ask_as(&world, &["ack", "t-1"], own() + 1, None);
        assert!(matches!(response, Response::Ok(_)), "{response:?}");
        let by = format!("uid:{}", own() + 1);
        assert_eq!(last_by(&world, a), ("rounds.acknowledged".into(), by));
    }
}

#[test]
fn under_on_a_pause_reports_its_caller_and_refuses_a_name_that_is_not() {
    let world = enforcing("on-pause-by", "on");
    for by in ["flywheel", "owner"] {
        let error = refusal(ask_as(&world, &["pause", "--by", by], own(), None));
        assert!(error.contains(by), "{error}");
        assert!(!world.shared.lock().paused, "{by} paused launching");
    }
    assert!(matches!(
        ask_as(&world, &["pause", "--by", "admin"], own(), None),
        Response::Ok(_)
    ));
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("admin"));
    ask_as(&world, &["resume"], own(), None);
    assert!(matches!(
        ask_as(&world, &["pause"], own(), None),
        Response::Ok(_)
    ));
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("admin"));
}

#[test]
fn under_on_by_must_be_the_caller_and_an_absent_one_is_the_caller() {
    let world = enforcing("on-by", "on");
    let a = world.ticket("a", TicketKind::Task);
    let surveyor = role_token(&world, "surveyor");
    let ask = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&surveyor));
    let before = world.store.events(a).unwrap().len();
    for args in [
        &["ack", "t-1"][..],
        &["unpark", "t-1"],
        &["answer", "t-1", "--text", "A"],
        &["settle", "t-1", "1", "--text", "R"],
        &["ticket", "close", "t-1", "--note", "split"],
        &["ticket", "tier", "t-1", "deep"],
    ] {
        let named: Vec<&str> = args.iter().copied().chain(["--by", "flywheel"]).collect();
        let error = refusal(ask(&named));
        assert!(
            error.contains("names flywheel but the caller is surveyor"),
            "{error}"
        );
    }
    let error = refusal(ask(&["close", "1", "--by", "flywheel"]));
    assert!(error.contains("names flywheel"), "{error}");
    assert_eq!(world.store.events(a).unwrap().len(), before);

    // Absent, or the caller's own name: the record carries the actor.
    let by = |name: &str| (name.to_string(), "surveyor".to_string());
    for args in [&["ack", "t-1"][..], &["ack", "t-1", "--by", "surveyor"]] {
        let response = ask(args);
        assert!(matches!(response, Response::Ok(_)), "{response:?}");
        assert_eq!(last_by(&world, a), by("rounds.acknowledged"));
    }
    assert!(matches!(ask(&["unpark", "t-1"]), Response::Ok(_)));
    assert_eq!(last_by(&world, a), by("unparked"));
    assert!(matches!(
        ask(&["ticket", "tier", "t-1", "deep"]),
        Response::Ok(_)
    ));
    assert_eq!(last_by(&world, a), by("tier.set"));
    park(&world, a, "questions");
    let response = ask(&["answer", "t-1", "--text", "A fade."]);
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
    let events = world.store.events(a).unwrap();
    let answered = &events[events.len() - 2];
    assert_eq!(answered.name, "questions.answered");
    assert_eq!(answered.payload["by"], "surveyor");
    assert_eq!(last_by(&world, a), by("unparked"));
    let close = ask(&["ticket", "close", "t-1", "--note", "split"]);
    assert!(matches!(close, Response::Ok(_)), "{close:?}");
    assert_eq!(last_by(&world, a), by("close.requested"));
    // Admin's records say admin.
    let b = world.ticket("b", TicketKind::Task);
    assert!(matches!(
        ask_as(&world, &["ack", "t-2"], own(), None),
        Response::Ok(_)
    ));
    assert_eq!(
        last_by(&world, b),
        ("rounds.acknowledged".into(), "admin".into())
    );
}

/// `yard settle` with no `--by`, through a real surveyor park.
#[test]
fn under_on_settle_is_any_roles_and_carries_its_name() {
    let mut world = enforcing("on-settle", "on");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            )],
            notes: Vec::new(),
        };
        jobs.script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![yard::types::FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: vec![yard::types::FindingId(1)],
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        jobs.script(JobKind::Verify, JobState::Succeeded, verify);
    }
    for _ in 0..10 {
        let events = world.store.events(a).unwrap();
        if events.last().is_some_and(|last| last.name == "parked") {
            break;
        }
        world.tick();
        world.clock.advance(WAIT);
        world.pr_green_at_pushed_head();
    }
    let events = world.store.events(a).unwrap();
    assert_eq!(events.last().unwrap().payload["reason"], "surveyor");

    let args = ["settle", "t-1", "1", "--text", "It refuses."];
    let lane = lane_token(&world, a);
    let error = refusal(ask_as(&world, &args, own() + 3, Some(&lane)));
    assert!(error.contains("may not settle findings"), "{error}");
    assert_eq!(world.last_event(a), "parked");

    // Any role settles, not only the surveyor the park went to.
    let switchyard = role_token(&world, "switchyard");
    let settled = ask_as(&world, &args, role_uid(), Some(&switchyard));
    assert!(matches!(settled, Response::Ok(_)), "{settled:?}");
    assert_eq!(last_by(&world, a), ("unparked".into(), "switchyard".into()));
}

/// [`enforcing`] under `on`, with `tables` added to the config.
fn enforcing_with(name: &str, tables: &str) -> World {
    let tables = tables.to_string();
    let world = World::with(name, move |text| {
        let text = text.replacen("enforce = \"off\"", "enforce = \"on\"", 1);
        let text = text
            .replacen(
                "builds = 1\n",
                "builds = 1\nworker_token = \"keys/lane.token\"\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        text + &tables
    });
    connect_worker(world)
}

/// Identities ticket 17: a role named only in the config holds every role
/// command. It settles, closes, pauses, raises a cap, cancels a job and
/// moves another role's park.
#[test]
fn a_role_named_only_in_the_config_holds_every_role_command() {
    let mut world = enforcing_with("on-config-role", "\n[roles.coordinator]\n");
    let a = world.ticket("a", TicketKind::Task);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        let review = JobOutput::Review {
            blocks_main: Vec::new(),
            findings: vec![(
                "UNDECIDED: does a full widget refuse a fifth item?".to_string(),
                Cause::Implementation,
            )],
            notes: Vec::new(),
        };
        jobs.script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            quotes: Vec::new(),
            reading: None,
            open: vec![yard::types::FindingId(1)],
            blocks_main: Vec::new(),
            new: Vec::new(),
            surveyor: vec![yard::types::FindingId(1)],
            preexisting: Vec::new(),
            causes: Vec::new(),
            elsewhere: Vec::new(),
            titles: Default::default(),
        };
        jobs.script(JobKind::Verify, JobState::Succeeded, verify);
    }
    for _ in 0..10 {
        let events = world.store.events(a).unwrap();
        if events.last().is_some_and(|last| last.name == "parked") {
            break;
        }
        world.tick();
        world.clock.advance(WAIT);
        world.pr_green_at_pushed_head();
    }
    assert_eq!(world.last_event(a), "parked");
    let token = role_token(&world, "coordinator");
    assert!(token.starts_with("yard_role_"));
    let ok = |args: &[&str]| match ask_as(&world, args, role_uid(), Some(&token)) {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{args:?}: {error}"),
    };

    // It posts, as before; records carry the bare name.
    let posted = ok(&[
        "post",
        "--from",
        "coordinator",
        "--to",
        "all",
        "--kind",
        "note",
        "--text",
        "Hello.",
    ]);
    assert_eq!(posted.value["sender"], "coordinator");

    // It settles the park that went to surveyor.
    ok(&["settle", "t-1", "1", "--text", "It refuses."]);
    assert_eq!(
        last_by(&world, a),
        ("unparked".into(), "coordinator".into())
    );

    // It moves flywheel's park to switchyard.
    let b = world.ticket("b", TicketKind::Task);
    park(&world, b, "job_failed");
    ok(&[
        "park",
        "move",
        "t-2",
        "--to",
        "switchyard",
        "--why",
        "a runner is down",
    ]);
    let moved = world.store.events(b).unwrap();
    let moved = moved.last().unwrap();
    assert_eq!(moved.name, "park.moved");
    assert_eq!(moved.payload["by"], "coordinator");

    // It closes a ticket.
    ok(&["ticket", "close", "t-2", "--note", "split"]);
    assert_eq!(
        last_by(&world, b),
        ("close.requested".into(), "coordinator".into())
    );

    // It cancels a running job.
    let c = world.ticket("c", TicketKind::Task);
    let run = world.store.start_run(c, "lane-host").unwrap();
    let job = world.store.new_job(run, c, JobKind::Build).unwrap();
    ok(&["job", "cancel", "t-3", "--why", "the wrong approach"]);
    let stopped = world.store.events(c).unwrap();
    let stopped = stopped.last().unwrap();
    assert_eq!(stopped.name, "job.stopped");
    assert_eq!(stopped.payload["job"], job.id.0);
    assert_eq!(stopped.payload["by"], "coordinator");
    assert_eq!(stopped.payload["why"], "the wrong approach");

    // It raises a cap.
    ok(&["caps", "--host", "lane-host", "--lanes", "5"]);
    assert_eq!(
        world.store.caps("lane-host").unwrap(),
        Some(Caps {
            lanes: 5,
            builds: 1
        })
    );

    // It pauses, and resumes its own pause with no reason.
    ok(&["pause", "--reason", "maintenance"]);
    assert_eq!(
        world.shared.lock().paused_by.as_deref(),
        Some("coordinator")
    );
    ok(&["resume"]);
    assert!(!world.shared.lock().paused);
}

/// Identities ticket 17, ruling 2: a role lifts any pause but the owner's.
/// Lifting another name's pause needs `--why`, is recorded with it, and is
/// reported to the pauser when the pauser is a role.
#[test]
fn a_role_resumes_another_names_pause_with_a_reason_but_not_the_owners() {
    use yard::store::{PostFilter, PostKind};

    let world = enforcing_with("on-resume", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let as_role = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&token));
    let pause = |by: &str| {
        let mut state = world.shared.lock();
        state.paused = true;
        state.pause_reason = Some("maintenance".to_string());
        state.paused_by = Some(by.to_string());
    };

    pause("owner");
    let error = refusal(as_role(&["resume", "--why", "it is late"]));
    assert!(error.contains("ask the owner"), "{error}");
    assert!(world.shared.lock().paused);

    pause("flywheel");
    let error = refusal(as_role(&["resume"]));
    assert!(error.contains("--why"), "{error}");
    assert!(world.shared.lock().paused);
    let resumed = as_role(&["resume", "--why", "the box is back"]);
    assert!(matches!(resumed, Response::Ok(_)), "{resumed:?}");
    assert!(!world.shared.lock().paused);
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Report),
            open_questions: false,
        })
        .unwrap();
    assert_eq!(reports.len(), 1, "{reports:?}");
    assert_eq!(reports[0].sender, "coordinator");
    assert!(
        reports[0].body.contains("the box is back"),
        "{}",
        reports[0].body
    );
    let mut actions = world.store.posts_since(Timestamp(0)).unwrap();
    actions.retain(|post| post.kind == PostKind::Action);
    let last = actions.last().unwrap();
    assert_eq!(
        (last.sender.as_str(), last.body.as_str()),
        ("coordinator", "Resumed launching: the box is back")
    );

    // admin's pause: lifted with a reason, and no report, admin being no role.
    pause("admin");
    let resumed = as_role(&["resume", "--why", "done"]);
    assert!(matches!(resumed, Response::Ok(_)), "{resumed:?}");
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "admin",
            after: 0,
            kind: Some(PostKind::Report),
            open_questions: false,
        })
        .unwrap();
    assert!(reports.is_empty(), "{reports:?}");
}

/// A second `pause` does not take a pause over: the owner's, or another
/// role's, stays theirs, so a bare `resume` cannot lift it afterwards.
#[test]
fn a_role_cannot_take_over_a_pause_another_name_set_by_pausing_again() {
    let world = enforcing_with("on-pause-takeover", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let as_role = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&token));
    let pause = |by: &str| {
        let mut state = world.shared.lock();
        state.paused = true;
        state.pause_reason = Some("maintenance".to_string());
        state.paused_by = Some(by.to_string());
    };

    pause("owner");
    let error = refusal(as_role(&["pause", "--reason", "mine now"]));
    assert!(error.contains("already paused by owner"), "{error}");
    {
        let state = world.shared.lock();
        assert_eq!(state.paused_by.as_deref(), Some("owner"));
        assert_eq!(state.pause_reason.as_deref(), Some("maintenance"));
    }
    let error = refusal(as_role(&["resume"]));
    assert!(error.contains("ask the owner"), "{error}");
    assert!(world.shared.lock().paused);

    // Another role's pause: a second role's pause leaves it theirs, and the
    // bare resume still needs a reason.
    pause("flywheel");
    let error = refusal(as_role(&["pause"]));
    assert!(error.contains("already paused by flywheel"), "{error}");
    assert_eq!(world.shared.lock().paused_by.as_deref(), Some("flywheel"));
    let error = refusal(as_role(&["resume"]));
    assert!(error.contains("--why"), "{error}");
    assert!(world.shared.lock().paused);

    // One's own pause is changed freely.
    pause("coordinator");
    let again = as_role(&["pause", "--reason", "longer"]);
    assert!(matches!(again, Response::Ok(_)), "{again:?}");
    assert_eq!(world.shared.lock().pause_reason.as_deref(), Some("longer"));
}

/// A worktree that cannot be read is not an absent one: `yard job stop`
/// stops nothing and records nothing, rather than a stop with no evidence.
#[test]
fn a_job_stop_whose_worktree_cannot_be_read_stops_nothing() {
    let world = enforcing_with("on-unreadable-worktree", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    world.store.new_job(run, a, JobKind::Build).unwrap();
    let args = ["job", "stop", "t-1", "--why", "wrong approach"];

    world.lanes.git.lock().unwrap().fail_next_state();
    let error = refusal(ask_as(&world, &args, role_uid(), Some(&token)));
    assert!(error.contains("could not be read"), "{error}");
    assert!(error.contains("not a git repository"), "{error}");
    assert_eq!(world.store.unfinished_jobs(a).unwrap().len(), 1);
    assert!(world.store.events(a).unwrap().is_empty());
    assert!(world.lanes.jobs.lock().unwrap().stopped().is_empty());

    // A ticket with no worktree is no failure: the stop is recorded with no
    // head and no paths.
    let stopped = ask_as(&world, &args, role_uid(), Some(&token));
    assert!(matches!(stopped, Response::Ok(_)), "{stopped:?}");
    assert_eq!(world.last_event(a), "job.stopped");
}

/// t-431: `yard job stop` and `yard lane stop`, by admin and by a role,
/// succeed once with a reason too long to be a headline and of more than one
/// line: the report to flywheel carries the headline yard builds, "<ticket>
/// was stopped by <actor>: <reason>" cut to 140 bytes, and the whole reason
/// in its body.
#[test]
fn a_stop_by_admin_or_a_role_reports_to_flywheel_with_a_built_headline() {
    use yard::store::{PostFilter, PostKind};

    let world = enforcing_with("on-stop-headline", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let first = "the widget holds four items, which the spec forbids, and this branch \
                 makes it worse with each round it runs; the plan is on the other ticket";
    let why = format!("\n  {first}  \nand a second line for the body");
    let cases = [
        ("job", "admin", None),
        ("job", "coordinator", Some(token.as_str())),
        ("lane", "admin", None),
        ("lane", "coordinator", Some(token.as_str())),
    ];
    for (n, (command, actor, token)) in cases.into_iter().enumerate() {
        let ticket = world.ticket(&format!("t{n}"), TicketKind::Task);
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
        let run = world.store.start_run(ticket, "lane-host").unwrap();
        world.store.new_job(run, ticket, JobKind::Build).unwrap();
        let id = ticket.to_string();
        let args = [command, "stop", id.as_str(), "--why", why.as_str()];
        let peer = if token.is_some() { role_uid() } else { own() };

        let output = match ask_as(&world, &args, peer, token) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{args:?}: {error}"),
        };

        let said = match command {
            "job" => output.text.starts_with("stopped build job"),
            _ => output.text == format!("Stopped {id}; it is parked"),
        };
        assert!(said, "{command}: {}", output.text);
        assert!(output.notes.is_empty(), "{:?}", output.notes);
        let stops: Vec<_> = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "job.stopped")
            .collect();
        assert_eq!(stops.len(), 1, "{command} by {actor}");
        assert_eq!(stops[0].payload["by"], actor);
        let reports: Vec<_> = world
            .store
            .read_posts(&PostFilter {
                addressee: "flywheel",
                after: 0,
                kind: Some(PostKind::Report),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.ticket == Some(ticket))
            .collect();
        assert_eq!(reports.len(), 1, "{command} by {actor}: {reports:?}");
        assert_eq!(reports[0].sender, actor);
        let headline = reports[0].headline.as_deref().unwrap();
        let reason = headline
            .strip_prefix(&format!("{id} was stopped by {actor}: "))
            .and_then(|rest| rest.strip_suffix('…'))
            .unwrap_or_else(|| panic!("{headline}"));
        assert!(reason.len() > 40 && first.starts_with(reason), "{headline}");
        assert!(headline.len() <= 140, "{headline}");
        assert!(reports[0].body.contains(first), "{}", reports[0].body);
        assert!(reports[0].body.contains("and a second line for the body"));
    }

    // A reason that fits is the headline's whole tail.
    assert_eq!(
        yard::cli::stop_headline(
            yard::types::TicketId(312),
            "admin",
            "duplicate of t-318\nmore"
        ),
        "t-312 was stopped by admin: duplicate of t-318"
    );
}

/// t-431 (D-431-1): a flywheel report that cannot be posted once the stop is
/// recorded is a warning beside the stop's confirmation, exit 0, never an
/// error that invites a retry: `job.stopped` stands once.
#[test]
fn a_stop_whose_report_cannot_be_posted_warns_and_still_succeeds() {
    use yard::store::{PostFilter, PostKind};

    let world = enforcing_with("on-stop-report-fails", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let db = rusqlite::Connection::open(&world.config().database).unwrap();
    db.execute_batch(
        "CREATE TRIGGER no_flywheel_post BEFORE INSERT ON posts
         WHEN NEW.addressee = 'flywheel' AND NEW.kind = 'report'
         BEGIN SELECT RAISE(ABORT, 'database is busy'); END;",
    )
    .unwrap();
    let cases = [
        ("job", "admin", None),
        ("job", "coordinator", Some(token.as_str())),
        ("lane", "admin", None),
        ("lane", "coordinator", Some(token.as_str())),
    ];
    for (n, (command, actor, token)) in cases.into_iter().enumerate() {
        let ticket = world.ticket(&format!("f{n}"), TicketKind::Task);
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
        let run = world.store.start_run(ticket, "lane-host").unwrap();
        world.store.new_job(run, ticket, JobKind::Build).unwrap();
        let id = ticket.to_string();
        let args = [command, "stop", id.as_str(), "--why", "duplicate of t-318"];
        let peer = if token.is_some() { role_uid() } else { own() };

        let output = match ask_as(&world, &args, peer, token) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{command} by {actor}: {error}"),
        };

        assert_eq!(output.code, 0, "{command} by {actor}");
        let said = match command {
            "job" => output.text.starts_with("stopped build job"),
            _ => output.text == format!("Stopped {id}; it is parked"),
        };
        assert!(said, "{command}: {}", output.text);
        assert_eq!(
            output.notes.len(),
            1,
            "{command} by {actor}: {:?}",
            output.notes
        );
        assert!(
            output.notes[0].contains("report to the role that takes the park was not posted"),
            "{:?}",
            output.notes
        );
        let stops = world
            .store
            .events(ticket)
            .unwrap()
            .into_iter()
            .filter(|event| event.name == "job.stopped")
            .count();
        assert_eq!(stops, 1, "{command} by {actor}");
    }
    let reports = world
        .store
        .read_posts(&PostFilter {
            addressee: "flywheel",
            after: 0,
            kind: Some(PostKind::Report),
            open_questions: false,
        })
        .unwrap();
    assert!(reports.is_empty(), "{reports:?}");
}

/// A role stops a lane and restarts the workers from the CLI, as the console's
/// buttons do; a lane may not.
#[test]
fn a_role_stops_a_lane_and_restarts_workers_and_a_lane_may_not() {
    let world = enforcing_with("on-lane-stop", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let as_role = |args: &[&str]| ask_as(&world, args, role_uid(), Some(&token));
    let ok = |args: &[&str]| match as_role(args) {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{args:?}: {error}"),
    };
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();

    // A ticket with no live claim is not a lane.
    let error = refusal(as_role(&["lane", "stop", "t-2", "--why", "stuck"]));
    assert!(error.contains("not running"), "{error}");

    // A stop gives its reason.
    let error = refusal(as_role(&["lane", "stop", "t-1", "--why", "  "]));
    assert!(error.contains("--why"), "{error}");
    assert!(world.store.events(a).unwrap().is_empty());

    // A ticket waiting on CI, with no job, is stopped: it parks `stopped`.
    let stopped = ok(&["lane", "stop", "t-1", "--why", "stuck"]);
    assert_eq!(stopped.text, "Stopped t-1; it is parked");
    let events = world.store.events(a).unwrap();
    let parked = events.last().unwrap();
    assert_eq!(parked.name, "parked");
    assert_eq!(parked.payload["reason"], "stopped");
    assert!(
        parked.payload["seen"]
            .as_str()
            .unwrap()
            .contains("coordinator"),
        "{parked:?}"
    );
    let actions: Vec<_> = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == yard::store::PostKind::Action)
        .map(|post| (post.sender, post.body))
        .collect();
    assert_eq!(
        actions,
        [("coordinator".to_string(), "Stopped t-1".to_string())]
    );
    let error = refusal(as_role(&["lane", "stop", "t-1", "--why", "stuck"]));
    assert!(error.contains("already parked"), "{error}");

    // The workers: the one this world's lane host runs is sent `restart`.
    let restarted = ok(&["restart", "workers"]);
    assert_eq!(restarted.text, "Restarted the workers on lane-host");
    // A role that is not in the config, and a role with nothing running.
    let error = refusal(as_role(&["restart", "role", "nobody"]));
    assert!(error.contains("no role is named nobody"), "{error}");
    let error = refusal(as_role(&["restart", "role", "coordinator"]));
    assert!(error.contains("nothing running"), "{error}");

    // A lane is refused all three.
    let lane = lane_token(&world, b);
    for args in [
        &["lane", "stop", "t-2", "--why", "stuck"][..],
        &["restart", "workers"],
        &["restart", "role", "coordinator"],
    ] {
        let error = refusal(ask_as(&world, args, own() + 3, Some(&lane)));
        assert!(error.contains("may not"), "{args:?}: {error}");
    }
}

/// Identities ticket 17: what stays refused to a role holding every role
/// command: tokens, the owner's passkeys and another role's rows.
#[test]
fn a_role_is_still_refused_tokens_passkeys_and_another_roles_rows() {
    let world = enforcing_with("on-still-refused", "\n[roles.coordinator]\n");
    let token = role_token(&world, "coordinator");
    let refused = |args: &[&str]| refusal(ask_as(&world, args, role_uid(), Some(&token)));
    for args in [
        &["token", "issue", "--identity", "surveyor"][..],
        &["token", "list"],
        &["token", "revoke", "--all"],
        &["owner", "enroll", "--label", "phone"],
    ] {
        refused(args);
    }
    let error = refused(&[
        "lesson",
        "add",
        "--role",
        "flywheel",
        "--kind",
        "fact",
        "--scope",
        "always",
        "--evidence",
        "P-1",
        "--text",
        "x",
    ]);
    assert!(
        error.contains("may not add a lesson for another role"),
        "{error}"
    );
    let error = refused(&[
        "commitment",
        "add",
        "--role",
        "flywheel",
        "--when",
        "ticket:1:closed",
        "--then",
        "T",
    ]);
    assert!(
        error.contains("may not add a commitment for another role"),
        "{error}"
    );
}

/// Console ticket 23: a post reaches a role when the role's own token reads
/// it, with no activation behind the token; a read made for a role by a lane
/// or by admin is not its pick-up.
#[test]
fn a_roles_own_token_picks_a_post_up_and_a_read_for_it_by_another_caller_does_not() {
    let world = enforcing("on-pick-up", "on");
    let as_role = |role: &str, args: &[&str]| {
        let token = role_token(&world, role);
        ask_as(&world, args, role_uid(), Some(&token))
    };
    let posted = as_role(
        "surveyor",
        &[
            "post", "--from", "surveyor", "--to", "flywheel", "--kind", "note", "--text", "hi",
        ],
    );
    let Response::Ok(posted) = posted else {
        panic!("post refused")
    };
    let id = posted.value["id"].as_i64().unwrap();
    let pickups = || world.store.pickups_in(id).unwrap();

    let admin = ask_as(&world, &["read", "--for", "flywheel"], own(), None);
    assert!(matches!(admin, Response::Ok(_)));
    let lane = lane_token(&world, world.ticket("a", TicketKind::Task));
    let by_lane = ask_as(
        &world,
        &["read", "--for", "flywheel"],
        own() + 3,
        Some(&lane),
    );
    assert!(matches!(by_lane, Response::Ok(_)));
    assert!(pickups().is_empty(), "{:?}", pickups());

    let read = as_role("flywheel", &["read", "--id", &id.to_string()]);
    assert!(matches!(read, Response::Ok(_)));
    let held = pickups();
    assert_eq!(held[&id].len(), 1);
    assert_eq!(held[&id][0].role, "flywheel");
}

/// Identities ticket 13: a lane reads the board and posts nothing; a role
/// acts only on its own commitments and lessons; a role that is not a
/// park's taker moves it and unparks it, and the record names that role.
#[test]
fn the_rows_the_later_designs_added_hold_by_the_callers_token() {
    let world = enforcing("on-later-rows", "on");
    let a = world.ticket("a", TicketKind::Task);
    let as_role = |role: &str, args: &[&str]| {
        let token = role_token(&world, role);
        ask_as(&world, args, role_uid(), Some(&token))
    };
    let ok = |role: &str, args: &[&str]| match as_role(role, args) {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{role} {args:?}: {error}"),
    };

    // A lane reads and waits, and is refused a post and a close.
    let lane = lane_token(&world, a);
    let as_lane = |args: &[&str]| ask_as(&world, args, own() + 3, Some(&lane));
    let post = |from: &str| {
        [
            "post", "--from", from, "--to", "flywheel", "--kind", "note", "--text", "hi",
        ]
        .map(String::from)
    };
    let args = post("lane:t-1");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let error = refusal(as_lane(&args));
    assert!(error.contains("may not post"), "{error}");
    let args = post("surveyor");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let root = ok("surveyor", &args).value["id"].as_i64().unwrap();
    let root = root.to_string();
    let error = refusal(as_lane(&["close", &root, "--by", "lane:t-1"]));
    assert!(error.contains("close a thread"), "{error}");
    match as_lane(&["read", "--for", "flywheel"]) {
        Response::Ok(read) => assert!(read.text.contains("hi"), "{}", read.text),
        Response::Error(error) => panic!("a lane reads: {error}"),
    }

    // Commitments: surveyor's own, which flywheel may not drop or finish.
    let added = ok(
        "surveyor",
        &[
            "commitment",
            "add",
            "--role",
            "surveyor",
            "--when",
            "ticket:1:closed",
            "--then",
            "T",
        ],
    );
    let id = format!("C-{}", added.value["id"].as_i64().unwrap());
    let error = refusal(as_role(
        "flywheel",
        &["commitment", "drop", &id, "--why", "W"],
    ));
    assert!(error.contains("another role's commitment"), "{error}");
    let error = refusal(as_role("flywheel", &["commitment", "done", &id]));
    assert!(error.contains("another role's commitment"), "{error}");
    ok("flywheel", &["commitment", "list", "--role", "surveyor"]);
    ok("surveyor", &["commitment", "drop", &id, "--why", "W"]);
    // Admin adds one for a role, through the service: the name it gives is
    // the role's, not its own.
    let admin = |args: &[&str]| ask_as(&world, args, own(), None);
    match admin(&[
        "commitment",
        "add",
        "--role",
        "surveyor",
        "--when",
        "ticket:1:closed",
        "--then",
        "T",
    ]) {
        Response::Ok(_) => {}
        Response::Error(error) => panic!("admin adds a commitment for a role: {error}"),
    }

    // Lessons: flywheel may not add one for surveyor or retire surveyor's.
    let lesson = |role: &str| {
        [
            "lesson",
            "add",
            "--role",
            role,
            "--kind",
            "fact",
            "--scope",
            "always",
            "--evidence",
            &format!("P-{root}"),
            "--text",
            "x",
        ]
        .map(String::from)
    };
    let args = lesson("surveyor");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let error = refusal(as_role("flywheel", &args));
    assert!(error.contains("lesson for another role"), "{error}");
    match admin(&args) {
        Response::Ok(_) => {}
        Response::Error(error) => panic!("admin adds a lesson for a role: {error}"),
    }
    let added = ok("surveyor", &args);
    let id = format!("L-{}", added.value["id"].as_i64().unwrap());
    let error = refusal(as_role(
        "flywheel",
        &["lesson", "retire", &id, "--why", "W"],
    ));
    assert!(error.contains("another role's lesson"), "{error}");
    ok("flywheel", &["lesson", "list", "--role", "surveyor"]);
    ok("surveyor", &["lesson", "retire", &id, "--why", "W"]);

    // A park for flywheel: surveyor moves it to switchyard, then unparks it
    // with a note, and both records name surveyor.
    park(&world, a, "job_failed");
    ok(
        "surveyor",
        &["park", "move", "t-1", "--to", "switchyard", "--why", "W"],
    );
    assert_eq!(last_by(&world, a), ("park.moved".into(), "surveyor".into()));
    ok("surveyor", &["unpark", "t-1", "--note", "go on"]);
    assert_eq!(last_by(&world, a), ("unparked".into(), "surveyor".into()));
}

#[test]
fn a_bare_built_in_token_row_is_its_role_and_a_role_that_left_the_config_is_unauthorized() {
    let world = enforcing_with("on-role-rows", "\n[roles.coordinator]\n");
    world.ticket("a", TicketKind::Task);
    let token_row = |identity: &str, token: &str| {
        let new = yard::store::NewToken {
            identity: identity.to_string(),
            hash: yard::service::actor::hash(token),
            scope: json!({}),
            bind_uid: Some(role_uid()),
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        world.store.issue_token(&new, "admin").unwrap();
    };
    // A row issued before roles carried `role:`.
    token_row("surveyor", "yard_role_old_surveyor");
    let tier = ["ticket", "tier", "t-1", "deep"];
    let tiered = ask_as(&world, &tier, role_uid(), Some("yard_role_old_surveyor"));
    assert!(matches!(tiered, Response::Ok(_)), "{tiered:?}");
    assert_eq!(last_by(&world, TicketId(1)).1, "surveyor");
    // A live token whose role is in no config.
    token_row("role:design", "yard_role_design");
    let listed = ask_as(
        &world,
        &["ticket", "list"],
        role_uid(),
        Some("yard_role_design"),
    );
    assert_eq!(refusal(listed), "unauthorized");
}

fn row(world: &World, identity: &str, token: &str) {
    let new = yard::store::NewToken {
        identity: identity.to_string(),
        hash: yard::service::actor::hash(token),
        scope: json!({}),
        bind_uid: Some(role_uid()),
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
}

#[test]
fn a_token_whose_role_left_the_config_is_unauthorized_under_every_enforce_value() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("retired-{enforce}"), enforce);
        world.ticket("a", TicketKind::Task);
        row(&world, "role:design", "yard_role_design");
        let listed = ask_as(
            &world,
            &["ticket", "list"],
            role_uid(),
            Some("yard_role_design"),
        );
        assert_eq!(refusal(listed), "unauthorized", "{enforce}");
    }
}

#[test]
fn a_retired_role_token_is_unauthorized_from_another_uid_too() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("retired-other-uid-{enforce}"), enforce);
        row(&world, "role:design", "yard_role_design");
        let listed = ask_as(
            &world,
            &["ticket", "list"],
            role_uid() + 1,
            Some("yard_role_design"),
        );
        assert_eq!(refusal(listed), "unauthorized", "{enforce}");
    }
}

#[test]
fn a_busy_database_does_not_let_a_retired_role_token_run_unchecked() {
    let world = enforcing("retired-busy", "off");
    row(&world, "role:design", "yard_role_design");
    let lock = rusqlite::Connection::open(&world.config().database).unwrap();
    lock.execute_batch("BEGIN IMMEDIATE").unwrap();
    let response = ask_as(&world, &["pause"], own() + 1, Some("yard_role_design"));
    lock.execute_batch("ROLLBACK").unwrap();
    assert!(matches!(response, Response::Error(_)), "{response:?}");
}

#[test]
fn revoking_a_built_in_role_by_identity_ends_its_bare_and_prefixed_rows() {
    let world = World::new("revoke-legacy-role");
    row(&world, "surveyor", "yard_role_old");
    row(&world, "role:surveyor", "yard_role_new");
    row(&world, "role:flywheel", "yard_role_other");
    let revoked = ask_as(
        &world,
        &["token", "revoke", "--identity", "role:surveyor"],
        own(),
        None,
    );
    let Response::Ok(revoked) = revoked else {
        panic!("{revoked:?}")
    };
    assert_eq!(revoked.text, "revoked 2");
    let live = world.store.live_tokens().unwrap();
    assert_eq!(live.len(), 1);
    assert_eq!(live[0].identity, "role:flywheel");
}

#[test]
fn completing_a_role_rotation_records_the_bare_role_name() {
    let world = enforcing_with("rotate-role-name", "\n[roles.coordinator]\n");
    let old = role_token(&world, "coordinator");
    let new = issued(ask_as(&world, &["token", "rotate"], role_uid(), Some(&old)));
    let used = ask_as(&world, &["ticket", "list"], role_uid(), Some(&new));
    assert!(matches!(used, Response::Ok(_)), "{used:?}");
    let old_row = world
        .store
        .token_by_hash(&yard::service::actor::hash(&old))
        .unwrap()
        .unwrap();
    assert_eq!(old_row.revoked_by.as_deref(), Some("coordinator"));
    let audit = world.store.audit_rows().unwrap();
    let revoke = audit
        .iter()
        .find(|(_, action, _)| action == "token.revoke")
        .unwrap();
    assert_eq!(revoke.0, "coordinator");
}

/// Order O1: a lane token is refused any priority, under every `enforce`
/// value, whatever `--by` it types.
#[test]
fn a_lane_token_sets_no_priority_whatever_by_it_names() {
    for enforce in ["warn", "on"] {
        let world = enforcing(&format!("lane-priority-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let lane = lane_token(&world, a);
        let ask = |args: &[&str]| ask_as(&world, args, own() + 3, Some(&lane));
        let set = ["ticket", "priority", "t-1", "low", "--by", "surveyor"];
        assert!(refusal(ask(&set)).contains("may not set a ticket's priority"));
        let new = [
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "t",
            "--priority",
            "low",
        ];
        assert!(refusal(ask(&new)).contains("may not set a ticket's priority"));
        assert!(world.store.events(a).unwrap().is_empty());
        assert_eq!(world.store.list_tickets().unwrap().len(), 1);
    }
}

#[test]
fn under_on_a_lane_unparks_only_its_own_ticket_and_only_a_park_that_is_no_brake() {
    let world = enforcing("on-lane-unpark", "on");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let lane = lane_token(&world, a);
    let unpark = |ticket: &str| ask_as(&world, &["unpark", ticket], own() + 3, Some(&lane));

    // Nothing parked: nothing for a lane to lift.
    assert!(refusal(unpark("t-1")).contains("not a park a lane may lift"));
    for reason in [
        "job_failed",
        "merge_conflict",
        "ci_failed",
        "head_moved",
        "pass_failed",
    ] {
        park(&world, a, reason);
        let response = unpark("t-1");
        assert!(
            matches!(response, Response::Ok(_)),
            "{reason}: {response:?}"
        );
        assert_eq!(last_by(&world, a), ("unparked".into(), "lane:t-1".into()));
    }
    for reason in [
        "round_limit",
        "questions",
        "surveyor",
        "ci_missing",
        "pr_closed",
        "no_progress",
    ] {
        park(&world, a, reason);
        let error = refusal(unpark("t-1"));
        assert!(
            error.contains("not a park a lane may lift"),
            "{reason}: {error}"
        );
        assert_eq!(world.last_event(a), "parked");
    }
    // A spend stop after a park a lane could lift is still a brake.
    park(&world, a, "ci_failed");
    let stop = json!({"tokens": 9, "median_tokens": 1});
    world.store.append_event(a, "spend.stopped", &stop).unwrap();
    assert!(matches!(unpark("t-1"), Response::Error(_)));
    // Another lane's ticket, whatever its park.
    park(&world, b, "ci_failed");
    let error = refusal(unpark("t-2"));
    assert!(error.contains("other than its own"), "{error}");
    assert_eq!(world.last_event(b), "parked");
    // A role lifts any of them.
    let flywheel = role_token(&world, "flywheel");
    let lifted = ask_as(&world, &["unpark", "t-2"], role_uid(), Some(&flywheel));
    assert!(matches!(lifted, Response::Ok(_)), "{lifted:?}");
}

#[test]
fn under_on_a_holder_is_named_only_by_admin() {
    let world = enforcing("on-holder", "on");
    let a = world.ticket("a", TicketKind::Task);
    let flywheel = role_token(&world, "flywheel");
    let claim = ["claim", "t-1", "--holder", "flywheel", "--lease-secs", "60"];
    let error = refusal(ask_as(&world, &claim, role_uid(), Some(&flywheel)));
    assert!(error.contains("may not claim"), "{error}");
    let run = ["run", "t-1", "--holder", "run@lane-host"];
    let error = refusal(ask_as(&world, &run, role_uid(), Some(&flywheel)));
    assert!(error.contains("--holder is admin only"), "{error}");
    let lane = lane_token(&world, a);
    let error = refusal(ask_as(&world, &run, own() + 3, Some(&lane)));
    assert!(error.contains("--holder is admin only"), "{error}");
    assert!(!world.store.is_claimed(a).unwrap());
    assert!(world.store.events(a).unwrap().is_empty());

    let claimed = ask_as(&world, &claim, own(), None);
    assert!(matches!(claimed, Response::Ok(_)), "{claimed:?}");
    assert_eq!(
        world.store.live_holder(a).unwrap().as_deref(),
        Some("flywheel")
    );
}

#[test]
fn direct_writes_carry_the_uid_whatever_by_says() {
    let world = World::new("direct-by");
    let a = world.ticket("a", TicketKind::Task);
    let path = &world.config_path;
    let direct = format!("direct:{}", own());
    cli::run(&cli(path, &["--direct", "ack", "t-1", "--by", "surveyor"])).unwrap();
    assert_eq!(
        last_by(&world, a),
        ("rounds.acknowledged".into(), direct.clone())
    );
    cli::run(&cli(path, &["--direct", "unpark", "t-1"])).unwrap();
    assert_eq!(last_by(&world, a), ("unparked".into(), direct.clone()));
    cli::run(&cli(path, &["--direct", "ticket", "tier", "t-1", "deep"])).unwrap();
    assert_eq!(last_by(&world, a), ("tier.set".into(), direct.clone()));
    let close = [
        "--direct", "ticket", "close", "t-1", "--note", "split", "--by", "x",
    ];
    cli::run(&cli(path, &close)).unwrap();
    assert_eq!(last_by(&world, a), ("close.requested".into(), direct));
}

#[test]
fn a_question_whose_body_is_not_the_question_object_is_refused_and_nothing_written() {
    let world = World::new("board-question-body");
    let path = &world.config_path;
    let post = |kind: &str, text: &str| {
        cli::run(&cli(
            path,
            &[
                "--direct", "post", "--from", "surveyor", "--to", "owner", "--kind", kind,
                "--text", text,
            ],
        ))
    };
    let mut missing = serde_json::from_str::<serde_json::Value>(&question("Tier?")).unwrap();
    missing.as_object_mut().unwrap().remove("recommendation");
    let mut wrong = serde_json::from_str::<serde_json::Value>(&question("Tier?")).unwrap();
    wrong["keep_list"] = json!("no");
    for bad in [
        "Tier?".to_string(),
        "[]".to_string(),
        missing.to_string(),
        wrong.to_string(),
    ] {
        let error = post("question", &bad).unwrap_err().to_string();
        assert!(
            error.contains("a question's body is a JSON object"),
            "{error}"
        );
    }
    let read = cli::run(&cli(path, &["--direct", "read", "--for", "owner"])).unwrap();
    assert_eq!(read.text, "");
    // Every other kind keeps a plain-text body.
    assert_eq!(post("note", "Tier?").unwrap().text, "1");
    assert_eq!(post("question", &question("Tier?")).unwrap().text, "2");
}

#[test]
fn a_question_option_takes_body_or_for_and_against_and_is_refused_with_neither_or_both() {
    let world = World::new("board-question-options");
    let path = &world.config_path;
    let post = |option: serde_json::Value| {
        let mut body = serde_json::from_str::<serde_json::Value>(&question("Tier?")).unwrap();
        body["options"] = json!([option]);
        cli::run(&cli(
            path,
            &[
                "--direct",
                "post",
                "--from",
                "surveyor",
                "--to",
                "owner",
                "--kind",
                "question",
                "--text",
                &body.to_string(),
            ],
        ))
    };
    let base = || json!({"key": "B", "label": "Wait", "recommended": false});
    let with = |fields: serde_json::Value| {
        let mut option = base();
        option
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        option
    };
    for (bad, says) in [
        (base(), "option B needs body"),
        (with(json!({"for": ["Quick."]})), "option B needs body"),
        (with(json!({"body": []})), "option B has an empty body"),
        (
            with(json!({"body": [], "for": ["Quick."], "against": ["Costly."]})),
            "option B has an empty body",
        ),
        (
            with(json!({"body": ["Prose."], "for": [], "against": []})),
            "option B has both body and for/against",
        ),
        (
            with(json!({"body": ["Prose."], "against": ["No."]})),
            "option B has both body and for/against",
        ),
    ] {
        let error = post(bad).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
    }
    let read = cli::run(&cli(path, &["--direct", "read", "--for", "owner"])).unwrap();
    assert_eq!(read.text, "", "a refused question writes nothing");
    let prose = with(json!({"body": ["First paragraph.", "Second paragraph."]}));
    assert_eq!(post(prose).unwrap().text, "1");
    let argued = with(json!({"for": ["Quick."], "against": ["Late."]}));
    assert_eq!(post(argued).unwrap().text, "2");
}

#[test]
fn a_request_over_the_limit_gets_an_error_and_is_not_buffered() {
    use std::io::{BufRead, Write};
    use yard::service::server::MAX_REQUEST;
    let world = World::new("socket-limit");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    // yardd answers once it has read the limit and closes: had it buffered
    // the rest, all 64 MiB would be written.
    let mut client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    client.set_read_timeout(Some(test_wait::bound())).unwrap();
    // Count what yardd accepted: at most the limit plus the socket's
    // buffers, so it cannot hold more than that.
    let chunk = vec![b'x'; 64 * 1024];
    let mut taken = 0_u64;
    let written = (0..1024).try_for_each(|_| {
        client.write_all(&chunk)?;
        taken += chunk.len() as u64;
        Ok::<_, std::io::Error>(())
    });
    assert!(written.is_err(), "yardd took 64 MiB with no newline");
    assert!(taken < 4 * MAX_REQUEST, "yardd took {taken} bytes");
    let mut line = String::new();
    std::io::BufReader::new(client)
        .read_line(&mut line)
        .unwrap();
    match serde_json::from_str::<Response>(&line).unwrap() {
        Response::Error(error) => assert!(error.contains("over 1048576 bytes"), "{error}"),
        Response::Ok(output) => panic!("answered: {output:?}"),
    }
}

#[test]
fn a_connection_over_the_cap_gets_an_error_and_an_idle_one_is_closed() {
    use yard::service::server::MAX_CONNECTIONS;
    let world = World::new("socket-cap");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket, None).unwrap();
    // Long enough that every idle connection is still open when the one over
    // the cap is accepted, even on a loaded host, and short enough that a
    // server closing after much longer than it fails the bound of ten times it
    // below.
    let timeout = Duration::from_secs(2);
    let server = Server {
        request_timeout: timeout,
        ..world.server()
    };
    // A slow CI host may not schedule yardd's accept loop for seconds: start
    // it late so the queue is full for longer than any fixed wait.
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(3));
        server.serve(listener)
    });

    let idle: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|_| std::os::unix::net::UnixStream::connect(&socket).unwrap())
        .collect();
    // macOS's listen backlog is 128: until yardd accepts one of the idle
    // connections, the queue is full and the kernel refuses the next connect.
    // Retry until yardd is accepting. The idle ones live `timeout` from their
    // accept, so this connect still lands over the cap.
    let mut over = None;
    wait_until("yardd to accept a connection over the cap", || {
        match std::os::unix::net::UnixStream::connect(&socket) {
            Ok(stream) => over = Some(stream),
            Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => {}
            Err(e) => panic!("connecting over the cap: {e}"),
        }
        over.is_some()
    });
    let over = over.unwrap();
    over.set_read_timeout(Some(test_wait::bound())).ok(); // EINVAL on macOS if yardd closed
    let mut line = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(over), &mut line).unwrap();
    match serde_json::from_str::<Response>(&line).unwrap() {
        Response::Error(error) => assert!(error.contains("connections open"), "{error}"),
        Response::Ok(output) => panic!("answered: {output:?}"),
    }
    // Each idle one is answered with an error once its time is up. The read
    // ends at yardd's close, which must come within ten times the configured
    // timeout: the read's own timeout is that bound, not a tighter clock.
    let mut first = idle.into_iter().next().unwrap();
    first.set_read_timeout(Some(timeout * 10)).ok(); // as above: the reply is buffered
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut first, &mut answer).unwrap();
    assert!(answer.contains("reading the request"), "{answer}");
}

#[test]
fn bind_makes_its_directory_closed_to_others_and_the_socket_0660() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("socket-mode");
    let socket = world.dir.join("run/yard/yardd.sock");
    let _listener = yard::service::bind(&socket, None).unwrap();
    let dir = socket.parent().unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir) & 0o007, 0, "{:o}", mode(dir));
    assert_eq!(mode(&socket), 0o660);
    let left: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "{left:?}");
}

#[test]
fn the_socket_refuses_a_post_from_owner_or_admin_and_writes_nothing() {
    let world = World::new("post-owner");
    let asked = ask_as(
        &world,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "question",
            "--text",
            &question("Approve?"),
        ],
        own() + 1,
        None,
    );
    assert!(matches!(asked, Response::Ok(_)), "{asked:?}");
    for (from, peer) in [
        ("owner", own() + 1),
        ("owner", own()),
        ("admin", own() + 1),
        ("admin", own()),
    ] {
        let refused = refusal(ask_as(
            &world,
            &[
                "post",
                "--from",
                from,
                "--kind",
                "answer",
                "--reply-to",
                "1",
                "--text",
                "A: approve",
            ],
            peer,
            None,
        ));
        assert!(refused.contains("console"), "{from} as {peer}: {refused}");
    }
    let posts = world.store.posts_since(Timestamp(0)).unwrap();
    assert_eq!(posts.len(), 1, "{posts:?}");
    let open = world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: None,
            open_questions: true,
        })
        .unwrap();
    assert_eq!(open.len(), 1, "the question is still open: {open:?}");
}

/// What a write as owner could leave: ticket t-1's events, the board's
/// posts, owner's role status and every commitment.
fn written(world: &World) -> (usize, usize, bool, usize) {
    use yard::store::CommitmentState::{Done, Dropped, Fired, Open};
    let all = [Open, Fired, Done, Dropped];
    (
        world.store.events(TicketId(1)).unwrap().len(),
        world.store.posts_since(Timestamp(0)).unwrap().len(),
        world.store.role_status("owner").unwrap().is_some(),
        world.store.commitments(None, &all).unwrap().len(),
    )
}

/// `args`, sent from yardd's uid and from another, under every `enforce`
/// value, after `setup` on a world with ticket t-1: refused as a write as
/// owner, and nothing written.
fn refused_as_owner(name: &str, args: &[&str], setup: impl Fn(&World)) {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("as-owner-{name}-{enforce}"), enforce);
        world.ticket("a", TicketKind::Task);
        setup(&world);
        let before = written(&world);
        for peer in [own(), own() + 1] {
            let error = refusal(ask_as(&world, args, peer, None));
            assert!(
                error.contains("on the socket; the owner writes from the console"),
                "{args:?} as {peer} under {enforce}: {error}"
            );
            assert_eq!(
                written(&world),
                before,
                "{args:?} as {peer} under {enforce}"
            );
        }
    }
}

#[test]
fn the_socket_refuses_a_close_by_owner_or_admin_and_the_topic_stays_open() {
    let open_question = |world: &World| {
        let root = yard::store::NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: yard::store::PostKind::Question,
            ticket: None,
            reply_to: None,
            body: question("Approve?"),
        };
        world.store.new_post(&root).unwrap();
    };
    for by in ["owner", "admin"] {
        refused_as_owner(
            &format!("close-{by}"),
            &["close", "1", "--by", by],
            |world| {
                open_question(world);
            },
        );
    }
    let world = World::new("close-owner-open");
    open_question(&world);
    refusal(ask_as(
        &world,
        &["close", "1", "--by", "owner"],
        own(),
        None,
    ));
    assert!(world.store.topic(1).unwrap().open);
}

#[test]
fn the_socket_refuses_a_close_by_yardd_and_the_park_stays_listed() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("close-yardd-{enforce}"), enforce);
        world.ticket("a", TicketKind::Task);
        park(&world, TicketId(1), "job_failed");
        let topic = world.store.parks().unwrap()[0].topic;
        for peer in [own(), own() + 1] {
            let error = refusal(ask_as(
                &world,
                &["close", &topic.to_string(), "--by", "yardd"],
                peer,
                None,
            ));
            assert!(error.contains("yardd closes its own topics"), "{error}");
        }
        assert_eq!(world.store.parks().unwrap().len(), 1, "{enforce}");
    }
}

#[test]
fn the_socket_refuses_an_ack_by_owner() {
    refused_as_owner("ack", &["ack", "t-1", "--by", "owner"], |_| {});
}

#[test]
fn the_socket_refuses_an_unpark_by_owner() {
    refused_as_owner("unpark", &["unpark", "t-1", "--by", "owner"], |world| {
        park(world, TicketId(1), "job_failed");
    });
}

#[test]
fn the_socket_refuses_an_adopt_by_owner() {
    let args = ["adopt", "t-1", "--by", "owner", "--note", "fixed by hand"];
    refused_as_owner("adopt", &args, |world| {
        park(world, TicketId(1), "head_moved");
    });
}

#[test]
fn the_socket_refuses_an_answer_by_owner() {
    let args = ["answer", "t-1", "--by", "owner", "--text", "A: yes"];
    refused_as_owner("answer", &args, |world| {
        park(world, TicketId(1), "questions");
    });
}

#[test]
fn the_socket_refuses_a_settle_by_owner() {
    let args = ["settle", "t-1", "1", "--by", "owner", "--text", "R"];
    refused_as_owner("settle", &args, |world| {
        park(world, TicketId(1), "surveyor");
    });
}

#[test]
fn the_socket_refuses_a_ticket_close_by_owner() {
    let args = ["ticket", "close", "t-1", "--note", "split", "--by", "owner"];
    refused_as_owner("ticket-close", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_ticket_tier_by_owner() {
    let args = ["ticket", "tier", "t-1", "deep", "--by", "owner"];
    refused_as_owner("ticket-tier", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_ticket_priority_by_owner() {
    let args = ["ticket", "priority", "t-1", "low", "--by", "owner"];
    refused_as_owner("ticket-priority", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_ticket_new_priority_by_owner() {
    let args = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "t",
        "--priority",
        "low",
        "--by",
        "owner",
    ];
    refused_as_owner("ticket-new-priority", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_status_for_owner() {
    let args = ["status", "--role", "owner", "--doing", "reviewing"];
    refused_as_owner("status", &args, |_| {});
}

#[test]
fn the_socket_refuses_a_commitment_for_owner() {
    let args = [
        "commitment",
        "add",
        "--role",
        "owner",
        "--when",
        "ticket:1:merged",
        "--then",
        "ship",
    ];
    refused_as_owner("commitment", &args, |_| {});
}

/// A clock that plays another writer: on one chosen reading it tries, once
/// and without waiting, to record a spend stop on t-1 from its own
/// connection.
struct Racing {
    inner: Arc<FakeClock>,
    database: PathBuf,
    calls: AtomicU32,
    fire_at: AtomicU32,
    /// Whether the other writer's stop was written.
    landed: AtomicBool,
}

impl yard::ports::clock::Clock for Racing {
    fn now(&self) -> Timestamp {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        if call == self.fire_at.load(Ordering::SeqCst) {
            let other = rusqlite::Connection::open(&self.database).unwrap();
            other.busy_timeout(Duration::ZERO).unwrap();
            let stop = other.execute(
                "INSERT INTO events (ticket_id, name, payload, at)
                 VALUES (1, 'spend.stopped', '{}', 0)",
                [],
            );
            self.landed.store(stop.is_ok(), Ordering::SeqCst);
        }
        self.inner.now()
    }
}

/// The table check and the write are one transaction: a spend stop that
/// another writer records after yardd admitted a lane's unpark either comes
/// after the unpark or refuses it. It never sits under the lane's `unparked`.
#[test]
fn under_on_a_brake_recorded_while_a_lane_unparks_is_never_lifted() {
    let world = enforcing("on-unpark-race", "on");
    let a = world.ticket("a", TicketKind::Task);
    let lane = lane_token(&world, a);
    let clock = Arc::new(Racing {
        inner: world.clock.clone(),
        database: world.config().database.clone(),
        calls: AtomicU32::new(0),
        fire_at: AtomicU32::new(0),
        landed: AtomicBool::new(false),
    });
    let server = Server {
        clock: clock.clone(),
        ..world.server()
    };
    let cli = Cli::try_parse_from(["yard", "--config", "c", "unpark", "t-1"]).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: Some(lane),
    };
    // Count the clock readings of one unpark: the last is the event's time,
    // read after the table check.
    park(&world, a, "job_failed");
    let response = server.answer_from(&request, own() + 3);
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
    let readings = clock.calls.swap(0, Ordering::SeqCst);
    assert!(readings > 0);

    // The same unpark, with the other writer arriving at that last reading.
    park(&world, a, "job_failed");
    clock.fire_at.store(readings, Ordering::SeqCst);
    let response = server.answer_from(&request, own() + 3);
    assert_eq!(clock.calls.load(Ordering::SeqCst), readings);
    let names: Vec<String> = world
        .store
        .events(a)
        .unwrap()
        .into_iter()
        .map(|event| event.name)
        .collect();
    let lifted = names.ends_with(&["spend.stopped".to_string(), "unparked".to_string()]);
    assert!(!lifted, "{names:?}");
    if clock.landed.load(Ordering::SeqCst) {
        assert!(matches!(response, Response::Error(_)), "{response:?}");
    }
}

#[test]
fn a_checked_write_checks_inside_its_transaction_and_writes_nothing_when_refused() {
    let world = World::new("checked-writes");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(60))
        .unwrap();
    // While the check runs, no other connection can write.
    let locked = || {
        let other = rusqlite::Connection::open(&world.config().database).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let written = other.execute("DELETE FROM claims", []);
        assert!(written.is_err(), "another writer got in during the check");
        Ok(())
    };
    let payload = json!({"by": "x"});
    let store = &world.store;
    store
        .append_event_checked(a, "unparked", &payload, locked)
        .unwrap();
    assert_eq!(world.last_event(a), "unparked");
    let no = || Err("no".to_string());
    let refused = store.append_event_checked(a, "unparked", &payload, no);
    assert_eq!(refused.unwrap_err().to_string(), "no");
    let refused = store.request_close_checked(a, "close.requested", &payload, no);
    assert_eq!(refused.unwrap_err().to_string(), "no");
    assert_eq!(store.events(a).unwrap().len(), 1);
    assert!(store.is_claimed(a).unwrap());
    store
        .request_close_checked(a, "close.requested", &payload, locked)
        .unwrap();
    assert_eq!(world.last_event(a), "close.requested");
    assert!(!store.is_claimed(a).unwrap());
}

/// A worker's close is checked against the claim and the record in the
/// transaction that writes it.
#[test]
fn under_on_a_worker_closes_only_a_merged_ticket_its_host_holds() {
    let world = enforcing("on-worker-close", "on");
    let a = world.ticket("a", TicketKind::Task);
    let worker = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:lane-host"],
        own(),
        None,
    ));
    let close = |world: &World| {
        let args = ["ticket", "close", "t-1", "--note", "merged"];
        ask_as(world, &args, own() + 4, Some(&worker))
    };
    let lease = Duration::from_secs(60);
    world.store.claim(a, "run@lane-host", lease).unwrap();
    assert!(refusal(close(&world)).contains("unless it holds its claim and the PR merged"));
    let merged = json!({"pr": 1, "commit": "c0ffee"});
    world.store.append_event(a, "merge.done", &merged).unwrap();
    let closed = close(&world);
    assert!(matches!(closed, Response::Ok(_)), "{closed:?}");
    assert_eq!(
        last_by(&world, a),
        ("close.requested".into(), "worker:lane-host".into())
    );
}

#[test]
fn under_on_a_worker_claims_as_its_host_and_names_no_holder() {
    let world = enforcing("on-worker-claim", "on");
    let a = world.ticket("a", TicketKind::Task);
    let worker = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:lane-host"],
        own(),
        None,
    ));
    let ask = |args: &[&str]| ask_as(&world, args, own() + 4, Some(&worker));
    for holder in ["run@lane-host", "run@elsewhere", "flywheel"] {
        let args = ["claim", "t-1", "--holder", holder, "--lease-secs", "60"];
        let error = refusal(ask(&args));
        assert!(error.contains("--holder is admin only"), "{error}");
    }
    assert!(!world.store.is_claimed(a).unwrap());
    let claimed = ask(&["claim", "t-1", "--lease-secs", "60"]);
    assert!(matches!(claimed, Response::Ok(_)), "{claimed:?}");
    let holder = world.store.live_holder(a).unwrap();
    assert_eq!(holder.as_deref(), Some("run@lane-host"));
    // Admin names one, and has to.
    world.ticket("b", TicketKind::Task);
    let bare = ask_as(&world, &["claim", "t-2", "--lease-secs", "60"], own(), None);
    assert!(refusal(bare).contains("give --holder"));
    let args = ["claim", "t-2", "--holder", "lane-a", "--lease-secs", "60"];
    assert!(matches!(
        ask_as(&world, &args, own(), None),
        Response::Ok(_)
    ));
}

/// Flake and host tickets are filed by the conductor's pass in yardd, never
/// through `ticket new`, so a worker's token creates no ticket of any kind.
#[test]
fn under_on_a_worker_creates_no_ticket_through_the_command() {
    let world = enforcing("on-worker-new", "on");
    let worker = issued(ask_as(
        &world,
        &["token", "issue", "--identity", "worker:lane-host"],
        own(),
        None,
    ));
    let new = ["ticket", "new", "--repo", "example/widgets", "--title", "T"];
    for kind in ["bug", "task", "sweep"] {
        let args: Vec<&str> = new.iter().copied().chain(["--kind", kind]).collect();
        let error = refusal(ask_as(&world, &args, own() + 4, Some(&worker)));
        assert!(
            error.contains("yardd files flake and host tickets itself"),
            "{error}"
        );
    }
    assert!(world.store.list_tickets().unwrap().is_empty());
    // A role still files one.
    let flywheel = role_token(&world, "flywheel");
    let filed = ask_as(&world, &new, role_uid(), Some(&flywheel));
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
}

/// A ticket's filer is the caller, not a name it types: under `warn` a role
/// that types another role's name is filed under its own, nobody files as
/// yardd, and admin, which may name a role, keeps what it types.
#[test]
fn a_ticket_is_filed_by_its_caller_and_never_by_yardd() {
    let world = enforcing("warn-filer", "warn");
    let flywheel = role_token(&world, "flywheel");
    let new = ["ticket", "new", "--repo", "example/widgets", "--title", "T"];
    let with = |by: &str| -> Vec<String> {
        new.iter()
            .map(|word| word.to_string())
            .chain(["--by".to_string(), by.to_string()])
            .collect()
    };
    let ask = |by: &str, uid: u32, token: Option<&str>| {
        let args = with(by);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        ask_as(&world, &args, uid, token)
    };
    for (uid, token) in [(role_uid(), Some(flywheel.as_str())), (own(), None)] {
        let error = refusal(ask("yardd", uid, token));
        assert!(error.contains("ticket filed by yardd"), "{error}");
    }
    assert!(world.store.list_tickets().unwrap().is_empty());
    let filed = ask("surveyor", role_uid(), Some(&flywheel));
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    let filed = ask("surveyor", own(), None);
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    let filers: Vec<String> = world
        .store
        .list_tickets()
        .unwrap()
        .into_iter()
        .map(|ticket| ticket.filed_by)
        .collect();
    assert_eq!(filers, ["flywheel", "surveyor"]);
}

/// `yardd` is reserved like `owner`: under every `enforce` value, from
/// admin, another uid and a role, `ticket new --by yardd` is refused and
/// files nothing. yardd's own filing, in the store, still records `yardd`.
#[test]
fn the_socket_refuses_a_ticket_filed_by_yardd_and_yardd_still_files_its_own() {
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "T",
        "--by",
        "yardd",
    ];
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("new-by-yardd-{enforce}"), enforce);
        let flywheel = role_token(&world, "flywheel");
        let peers = [
            (own(), None),
            (own() + 1, None),
            (role_uid(), Some(flywheel.as_str())),
        ];
        for (peer, token) in peers {
            let error = refusal(ask_as(&world, &new, peer, token));
            assert!(
                error.contains("yardd is reserved"),
                "as {peer} under {enforce}: {error}"
            );
        }
        assert!(world.store.list_tickets().unwrap().is_empty(), "{enforce}");
    }
    let world = World::new("new-by-yardd-internal");
    let on = world.ticket("a", TicketKind::Task);
    let lease = Duration::from_secs(60);
    world.store.claim(on, "lane-a", lease).unwrap();
    let held = yard::store::Held {
        ticket: on,
        holder: "lane-a",
        lease,
    };
    let flake = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: "Flake".to_string(),
        body: String::new(),
        kind: TicketKind::Bug,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let filed = world
        .store
        .file_once(held, "flake.filed", &[("t1".to_string(), flake)], &[])
        .unwrap();
    assert_eq!(world.store.ticket(filed[0]).unwrap().filed_by, "yardd");
}

/// A world with two hosts: `lane-host`, in yardd, with one lane, and
/// `far-host`, through a worker, with one lane. `edit` changes the config
/// text further.
fn two_hosts(name: &str, edit: impl FnOnce(String) -> String) -> World {
    let world = World::with(name, |text| {
        let text = text
            .replacen("lanes = 2\n", "lanes = 1\n", 1)
            .replacen(
                "\n[github]\n",
                "\n[hosts.far-host]\nlanes = 1\nbuilds = 1\nworker_token = \"keys/far.token\"\n\n[github]\n",
                1,
            )
            .replacen(
                "[service]\n",
                "[service]\nworker_listen = \"127.0.0.1:7979\"\n",
                1,
            );
        edit(text)
    });
    world.pending_ci();
    world
}

/// The host a ticket's latest `placed` names.
fn placed_on(world: &World, ticket: TicketId) -> Option<String> {
    let events = world.store.events(ticket).unwrap();
    yard::dispatcher::placed(&events).map(ToString::to_string)
}

/// parks.md P2: a host whose worker drops holds the tickets placed there in
/// one `host:<name>` condition, which `yard status` lists and which clears on
/// reconnect. It raises no alert of its own: worker.md's host alert is the
/// one (D-341-1).
#[test]
fn a_host_whose_worker_drops_holds_its_tickets_in_one_condition_alerted_once() {
    use yard::store::{PostFilter, PostKind};

    let mut world = two_hosts("host-wait", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);

    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    world.tick();
    let status = world.ask(&["status"]);
    let conditions = status.value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:far-host");
    assert_eq!(conditions[0]["role"], "switchyard");
    assert_eq!(conditions[0]["tickets"], json!([b.to_string()]));
    assert!(
        status
            .text
            .contains("wait: host:far-host\tswitchyard\t1 tickets"),
        "{}",
        status.text
    );

    let posts = |world: &World, kind| {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(kind),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd")
            .map(|post| post.body)
            .collect::<Vec<_>>()
    };
    world.clock.advance(Duration::from_secs(29 * 60));
    world.tick();
    assert_eq!(posts(&world, PostKind::Alert), Vec::<String>::new());
    world.clock.advance(Duration::from_secs(2 * 60));
    world.tick();
    world.tick();
    let waits = |world: &World, kind| {
        posts(world, kind)
            .into_iter()
            .filter(|body| body.starts_with("Wait host:"))
            .collect::<Vec<_>>()
    };
    assert_eq!(waits(&world, PostKind::Alert), Vec::<String>::new());
    assert_eq!(
        world.ask(&["status"]).value["conditions"]
            .as_array()
            .unwrap()
            .len(),
        1
    );

    let _again = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    world.tick();
    assert_eq!(waits(&world, PostKind::Note), Vec::<String>::new());
    let status = world.ask(&["status"]).value;
    assert_eq!(status["conditions"], json!([]));
}

/// parks.md P2: a ticket placed on a host that dropped still waits for it
/// once its claim has lapsed, and a condition is opened for it by a sweep
/// that first sees the host gone long after the claim ended.
#[test]
fn a_host_down_counts_a_placed_ticket_whose_claim_has_lapsed() {
    let mut world = two_hosts("host-wait-lapsed", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);

    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    // Hours pass with no sweep: the lease ends, and the record still places
    // the ticket on the host.
    world.clock.advance(Duration::from_secs(5 * 60 * 60));
    assert_eq!(world.store.held_by("run@far-host").unwrap(), []);
    world.tick();
    let status = world.ask(&["status"]);
    let hosts: Vec<_> = status.value["conditions"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|open| open["name"] == "host:far-host")
        .collect();
    assert_eq!(hosts.len(), 1, "{status:?}");
    assert_eq!(hosts[0]["tickets"], json!([b.to_string()]));
}

#[test]
fn a_ready_ticket_goes_to_the_connected_host_with_free_lanes() {
    let mut world = two_hosts("placement", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    // A tie goes to the first host in the config; then each host has one
    // lane, so the second ticket goes to the host with the lane free.
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);
    // Both lanes are taken: the third waits.
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, c), None);

    let status = world.ask(&["status"]).value;
    let hosts = status["hosts"].as_array().unwrap();
    assert_eq!(hosts[0]["name"], "lane-host");
    assert_eq!(hosts[0]["connected"], true);
    assert_eq!(hosts[0]["in_process"], true);
    assert_eq!(
        hosts[0]["lanes"],
        json!({"in_use": 1, "cap": 1, "waiting": 1})
    );
    assert_eq!(hosts[1]["name"], "far-host");
    assert_eq!(hosts[1]["connected"], true);
    assert_eq!(hosts[1]["in_process"], false);
    assert_eq!(hosts[1]["down_since"], json!(null));
    assert_eq!(
        hosts[1]["lanes"],
        json!({"in_use": 1, "cap": 1, "waiting": 1})
    );
    assert_eq!(hosts[1]["builds"], json!({"in_use": 0, "cap": 1}));
}

#[test]
fn a_ticket_pinned_to_a_full_host_waits_while_another_host_has_a_lane() {
    let mut world = two_hosts("pinned", |text| {
        text.replacen("lanes = 1\n", "lanes = 2\n", 1)
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    // b was placed on far-host by an earlier pass.
    let payload = json!({"host": "far-host"});
    world.store.append_event(b, "placed", &payload).unwrap();
    // a can go anywhere: lane-host has two lanes free, far-host one.
    assert_eq!(world.tick(), [b, a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [b]);

    // c, pinned to far-host, waits for its lane though lane-host has one.
    let c = world.ticket("c", TicketKind::Task);
    world.store.append_event(c, "placed", &payload).unwrap();
    assert_eq!(world.tick(), []);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-3"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a run of a ticket pinned to a full host started");
    };
    assert!(
        refused.contains("all 1 lanes on far-host are taken"),
        "{refused}"
    );
    // Asked for another host, it is refused too: it is placed.
    let request = Request {
        command: Cli::try_parse_from([
            "yard",
            "--config",
            "c",
            "run",
            "t-3",
            "--host",
            "lane-host",
        ])
        .unwrap()
        .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a pinned ticket ran on another host");
    };
    assert!(
        refused.contains("placed on far-host, not lane-host"),
        "{refused}"
    );
}

/// The error a request gets, or a panic when it succeeds.
fn refused(world: &World, args: &[&str]) -> String {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Error(error) => error,
        Response::Ok(output) => panic!("{args:?} was not refused: {}", output.text),
    }
}

/// A ticket of `example/widgets` whose text came from outside the team.
fn outside_ticket(world: &World, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: "example/widgets".to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let moved = yard::store::Moved {
        outside: true,
        ..Default::default()
    };
    world.store.new_ticket_moved(&new, &moved).unwrap().id
}

/// identities.md section 3, ticket 12: a host whose worker sets
/// `only_marked` is offered only tickets marked for it whose text came from
/// inside the team, by the dispatcher and by `yard run --host` alike.
#[test]
fn a_host_that_takes_only_marked_tickets_is_offered_only_inside_tickets_marked_for_it() {
    // lane-host runs through a worker that is not connected; far-host's
    // worker takes only marked tickets.
    let mut world = two_hosts("only-marked", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let unmarked = world.ticket("unmarked", TicketKind::Task);
    let outside = outside_ticket(&world, "outside");
    let marked = world.ticket("marked", TicketKind::Task);
    // The command refuses to mark an outside ticket for this host; the mark
    // is set under it, as for a ticket that became outside after its mark.
    let error = refused(&world, &["ticket", "mark", "t-2", "host:far-host"]);
    assert!(
        error.contains("t-2's text came from outside the team"),
        "{error}"
    );
    world
        .store
        .set_host_mark(outside, Some("far-host"), "surveyor")
        .unwrap();
    world.ask(&["ticket", "mark", "t-3", "host:far-host"]);

    assert_eq!(world.tick(), [marked]);
    assert_eq!(placed_on(&world, marked).as_deref(), Some("far-host"));
    assert_eq!(placed_on(&world, unmarked), None);
    assert_eq!(placed_on(&world, outside), None);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([
            {"ticket": "t-1", "repo": "example/widgets",
             "why": "every connected host that lists example/widgets takes only tickets marked for it"},
            {"ticket": "t-2", "repo": "example/widgets",
             "why": "held for host far-host: far-host takes only marked tickets, and t-2's text came from outside the team"},
        ])
    );
    let show = world.ask(&["ticket", "show", "t-2"]);
    assert!(
        show.text.contains("\nmarked: host:far-host")
            && show
                .text
                .contains("\nunplaced: held for host far-host: far-host takes only"),
        "{}",
        show.text
    );

    // An explicit run on the host is held to the same rules, and writes nothing.
    let error = refused(&world, &["run", "t-1", "--host", "far-host"]);
    assert!(
        error.contains("far-host takes only tickets marked host:far-host"),
        "{error}"
    );
    let error = refused(&world, &["run", "t-2", "--host", "far-host"]);
    assert!(error.contains("came from outside the team"), "{error}");
    // So is a claim as the host's holder.
    let error = refused(
        &world,
        &[
            "claim",
            "t-1",
            "--holder",
            "run@far-host",
            "--lease-secs",
            "60",
        ],
    );
    assert!(
        error.contains("t-1 not claimed: far-host takes only"),
        "{error}"
    );
    for ticket in [unmarked, outside] {
        assert_eq!(placed_on(&world, ticket), None);
        assert!(
            world
                .store
                .held_by("run@far-host")
                .unwrap()
                .iter()
                .all(|id| *id != ticket)
        );
    }
}

/// identities.md section 3, ticket 12: a ticket marked for a host runs on
/// no other, and while its host cannot take it the reason is shown.
#[test]
fn a_ticket_marked_for_a_host_runs_on_no_other_and_says_why_it_waits() {
    let mut world = two_hosts("marked-elsewhere", |text| text);
    let a = world.ticket("a", TicketKind::Task);
    // far-host's worker is not connected: the mark is taken, and the ticket
    // is held for its host, not run on lane-host, which has a lane free.
    let marked = world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(marked.value["name"], "ticket.marked");
    assert_eq!(
        world.store.ticket(a).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": "held for host far-host: down"}])
    );
    assert!(
        status
            .text
            .contains("unplaced: t-1 (example/widgets): held for host far-host: down"),
        "{}",
        status.text
    );
    let error = refused(&world, &["run", "t-1", "--host", "lane-host"]);
    assert!(
        error.contains("t-1 is marked for host far-host, not lane-host"),
        "{error}"
    );
    let error = refused(&world, &["run", "t-1"]);
    assert!(error.contains("marked for host far-host"), "{error}");
    let error = refused(
        &world,
        &[
            "claim",
            "t-1",
            "--holder",
            "run@lane-host",
            "--lease-secs",
            "60",
        ],
    );
    assert!(
        error.contains("marked for host far-host, not lane-host"),
        "{error}"
    );
    let error = refused(
        &world,
        &["claim", "t-1", "--holder", "someone", "--lease-secs", "60"],
    );
    assert!(error.contains("claimed only as run@far-host"), "{error}");
    assert_eq!(placed_on(&world, a), None);

    // Its host back, it runs there.
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    assert_eq!(world.tick(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("far-host"));
}

/// identities.md section 3, D-162-1: a ticket marked for a host that
/// `yard host forget` took it from, and unparked, runs on no other host; and
/// a marked ticket that holds a claim says why it waits as a ready one does.
#[test]
fn a_forgotten_marked_ticket_runs_on_no_other_host_and_a_held_one_says_why_it_waits() {
    let mut world = two_hosts("mark-forgotten", |text| text);
    let far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [a]);

    // Its host drops: the ticket holds a claim, so it is no ready ticket,
    // and still says why it does not run.
    let connection = world.shared.workers.get("far-host").unwrap();
    world.shared.workers.remove(&connection);
    world.tick();
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": "held for host far-host: down"}])
    );
    drop(far);

    // `host forget` parks it host_lost and drops the claim; unparked, it is
    // judged where it would run now, the service host, and refused there.
    park(&world, a, "host_lost");
    world.store.release_claim(a, "run@far-host").unwrap();
    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    let mut medians = yard::dispatcher::Medians::new();
    let admitted = yard::dispatcher::admit(
        &world.store,
        world.config(),
        &*world.lanes,
        &world.shared,
        a,
        None,
        &mut medians,
    )
    .unwrap();
    let why = admitted.unwrap_err();
    assert!(
        why.contains("t-1 is marked for host far-host, not lane-host"),
        "{why}"
    );
}

/// identities.md section 3, D-162-2: a host that turns `only_marked` drains
/// the unmarked ticket it holds and takes no new unmarked one; a ticket whose
/// mark was set and cleared after its claim is not drained.
#[test]
fn a_host_that_turns_only_marked_drains_what_it_holds_and_takes_nothing_new() {
    let world = two_hosts("mark-drain", |text| text);
    let far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    let lease = std::time::Duration::from_secs(600);
    world.store.claim(a, "run@far-host", lease).unwrap();
    world.store.claim(c, "run@far-host", lease).unwrap();
    // Its worker reports `only_marked` after the claims.
    world
        .shared
        .workers
        .remove(&world.shared.workers.get("far-host").unwrap());
    drop(far);
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    world.ask(&["ticket", "mark", "t-3", "host:far-host"]);
    world.ask(&["ticket", "mark", "t-3", "host", "--clear"]);

    let admit = |ticket| {
        let mut medians = yard::dispatcher::Medians::new();
        yard::dispatcher::admit(
            &world.store,
            world.config(),
            &*world.lanes,
            &world.shared,
            ticket,
            Some("far-host"),
            &mut medians,
        )
        .unwrap()
    };
    assert_eq!(admit(a), Ok("far-host".to_string()));
    let why = admit(b).unwrap_err();
    assert!(why.contains("far-host takes only tickets marked"), "{why}");
    let why = admit(c).unwrap_err();
    assert!(why.contains("far-host takes only tickets marked"), "{why}");
}

/// identities.md section 3, D-162-1: a marked ticket that keeps its claim
/// through a park, unparked while its host's lanes are full, says it is held
/// for the host.
#[test]
fn a_held_marked_ticket_waiting_for_a_lane_says_it_is_held_for_its_host() {
    let mut world = two_hosts("mark-waiting", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    world.ask(&["ticket", "mark", "t-2", "host:far-host"]);
    assert_eq!(world.tick(), [a]);
    // a parks and frees far-host's one lane for b; unparked, it waits.
    park(&world, a, "job_failed");
    assert_eq!(world.tick(), [b]);
    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.clock.advance(WAIT);
    // b's pass goes on; a's is refused for want of a lane.
    assert_eq!(world.tick(), [b]);
    assert_eq!(world.store.held_by("run@far-host").unwrap(), [a, b]);

    let status = world.ask(&["status"]);
    let unplaced = status.value["unplaced"].as_array().unwrap();
    assert_eq!(unplaced.len(), 1, "{unplaced:?}");
    assert_eq!(unplaced[0]["ticket"], "t-1");
    let why = unplaced[0]["why"].as_str().unwrap();
    assert!(why.starts_with("held for host far-host: "), "{why}");
    assert!(why.contains("far-host"), "{why}");
}

/// identities.md section 3, D-162-1: the mark is read when the claim is
/// written. A mark cleared after admission lets nothing through to a host
/// that takes only marked tickets.
#[test]
fn a_mark_cleared_after_admission_is_seen_at_the_claim() {
    let world = two_hosts("mark-cleared", |text| text);
    let _far = fake_worker_with(&world.shared, "far-host", &["example/widgets"], None, true);
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    let mut medians = yard::dispatcher::Medians::new();
    let admitted = yard::dispatcher::admit(
        &world.store,
        world.config(),
        &*world.lanes,
        &world.shared,
        a,
        Some("far-host"),
        &mut medians,
    )
    .unwrap();
    assert_eq!(admitted, Ok("far-host".to_string()));

    world.ask(&["ticket", "mark", "t-1", "host", "--clear"]);

    // The conductor's store, as `LiveLanes::pass` opens it.
    let conductor = Store::open_configured(world.config(), world.clock.clone())
        .unwrap()
        .with_only_marked(yard::dispatcher::only_marked_hosts(
            world.config(),
            &world.shared,
        ));
    let error = conductor
        .claim(a, "run@far-host", std::time::Duration::from_secs(60))
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("t-1 not claimed: far-host takes only tickets marked"),
        "{error}"
    );
    assert!(world.store.held_by("run@far-host").unwrap().is_empty());
}

/// identities.md section 3, D-162-1: `yard ticket mark` refuses a mark that
/// could never be placed, replaces a mark, and `host --clear` removes it.
#[test]
fn ticket_mark_refuses_a_mark_no_host_would_take_and_replaces_or_clears() {
    let world = two_hosts("mark-command", |text| text);
    let _far = fake_worker_with(&world.shared, "far-host", &["example/other"], None, true);
    let a = world.ticket("a", TicketKind::Task);
    let _outside = outside_ticket(&world, "outside");
    let events = || world.store.events(a).unwrap().len();
    let before = events();
    for (args, why) in [
        (
            &["ticket", "mark", "t-1", "host:nowhere"][..],
            "host nowhere is not in yardd's [hosts]",
        ),
        (
            &["ticket", "mark", "t-1", "host:far-host"],
            "far-host does not list example/widgets",
        ),
        (
            &["ticket", "mark", "t-1", "far-host"],
            "far-host is not a mark: give host:<name>",
        ),
        (&["ticket", "mark", "t-1", "host:"], "is not a mark"),
        (
            &["ticket", "mark", "t-1", "host:lane-host", "--clear"],
            "give `host --clear`",
        ),
    ] {
        let error = refused(&world, args);
        assert!(error.contains(why), "{args:?}: {error}");
    }
    assert_eq!(events(), before);
    assert_eq!(world.store.ticket(a).unwrap().host_mark, None);

    // An outside ticket marked for a host that takes any ticket is fine.
    world.ask(&["ticket", "mark", "t-2", "host:lane-host"]);
    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    let show = world.ask(&["ticket", "show", "t-1"]);
    assert_eq!(show.value["host_mark"], "lane-host");
    // A second mark replaces the first; a clear removes it.
    world
        .shared
        .workers
        .remove(&world.shared.workers.get("far-host").unwrap());
    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(
        world.store.ticket(a).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    let cleared = world.ask(&["ticket", "mark", "t-1", "host", "--clear"]);
    assert!(
        cleared.text.contains("host mark cleared"),
        "{}",
        cleared.text
    );
    assert_eq!(world.store.ticket(a).unwrap().host_mark, None);
}

/// A ticket placed on far-host, which holds its claim, and whose worker is
/// gone: the ticket a role moves to lane-host.
fn placed_far(world: &World, title: &str) -> TicketId {
    let ticket = world.ticket(title, TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world
        .store
        .append_event(ticket, "placed", &payload)
        .unwrap();
    let lease = std::time::Duration::from_secs(600);
    world.store.claim(ticket, "run@far-host", lease).unwrap();
    ticket
}

/// A job of `ticket` on far-host, ended: its id.
fn ended_job(world: &World, ticket: TicketId) -> i64 {
    let run = world.store.start_run(ticket, "far-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world
        .store
        .finish_job(job.id, JobState::Failed, "failed", None)
        .unwrap();
    job.id.0
}

fn wip(world: &World, ticket: TicketId, name: &str, job: i64) {
    let payload = match name {
        "wip.saved" => json!({"commit": format!("saved{job}"), "after_job": job}),
        _ => json!({"error": "refused", "after_job": job}),
    };
    world.store.append_event(ticket, name, &payload).unwrap();
}

fn last_event(world: &World, ticket: TicketId, name: &str) -> serde_json::Value {
    let events = world.store.events(ticket).unwrap();
    events
        .into_iter()
        .rfind(|row| row.name == name)
        .unwrap()
        .payload
}

/// parks.md section 3, "Moving a placed ticket" (t-199, D-141-1): a ticket
/// that is not parked and has had no job end moves with no `--from-branch`;
/// the move releases the old host's claim and the ticket runs on the new one.
#[test]
fn a_placed_ticket_with_no_job_ended_moves_with_saved_none() {
    let mut world = two_hosts("move-none", |text| text);
    let a = placed_far(&world, "a");

    let moved = world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    assert_eq!(moved.value["name"], "placement.moved");
    assert_eq!(
        moved.value["payload"],
        json!({"from": "far-host", "to": "lane-host", "by": "admin", "saved": "none"})
    );
    assert!(
        moved.text.contains("t-1 moved from far-host to lane-host"),
        "{}",
        moved.text
    );
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(
        world.store.ticket(a).unwrap().host_mark.as_deref(),
        Some("lane-host")
    );
    assert!(world.store.held_by("run@far-host").unwrap().is_empty());

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
}

/// D-199-1: a ticket parked `environment` moves; the park stays open with
/// its taker and gets one line, and the unpark runs it on the new host.
#[test]
fn a_ticket_parked_environment_moves_and_its_park_stays_open() {
    let mut world = two_hosts("move-parked", |text| text);
    let a = placed_far(&world, "a");
    let job = ended_job(&world, a);
    wip(&world, a, "wip.saved", job);
    park(&world, a, "environment");
    let taker = world.store.parks().unwrap()[0].taker.clone();

    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], format!("saved{job}"));
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    let parks = world.store.parks().unwrap();
    assert_eq!(parks.len(), 1);
    assert_eq!(
        (parks[0].reason.as_str(), &parks[0].taker),
        ("environment", &taker)
    );
    let topic = world.store.topic(parks[0].topic).unwrap();
    assert!(topic.open);
    let lines: Vec<_> = topic
        .replies
        .iter()
        .map(|post| post.body.as_str())
        .collect();
    // The board writes host names as `[host]`.
    assert_eq!(lines, ["Moved from [host] to [host] by admin"]);
    assert!(world.store.parked(a).unwrap());
    assert_eq!(world.tick(), []);

    world.ask(&["unpark", "t-1"]);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
}

/// parks.md section 3: a move whose saved work may be stale is refused and
/// writes nothing, and `--from-branch` lets each through.
#[test]
fn a_move_with_no_save_after_the_last_job_is_refused_unless_from_branch() {
    let world = two_hosts("move-unsaved", |text| text);
    type Setup = fn(&World, TicketId);
    // With nothing pushed, `--from-branch` records the newest save, or
    // `none` when there is none (D-396-1).
    let cases: [(&str, Setup, &str, &str); 3] = [
        (
            "no record",
            |world, t| {
                ended_job(world, t);
            },
            "ended and nothing saved its work",
            "none",
        ),
        (
            "failed",
            |world, t| {
                let job = ended_job(world, t);
                wip(world, t, "wip.failed", job);
            },
            "failed (refused)",
            "none",
        ),
        (
            "older",
            |world, t| {
                let job = ended_job(world, t);
                wip(world, t, "wip.saved", job);
                ended_job(world, t);
            },
            "the last save is older than job",
            "saved",
        ),
    ];
    for (n, (case, setup, why, saved)) in cases.into_iter().enumerate() {
        let ticket = placed_far(&world, case);
        setup(&world, ticket);
        let id = format!("t-{}", n + 1);
        let before = world.store.events(ticket).unwrap().len();
        let error = refused(&world, &["ticket", "mark", &id, "host:lane-host"]);
        assert!(
            error.contains(why) && error.contains("--from-branch"),
            "{case}: {error}"
        );
        assert_eq!(world.store.events(ticket).unwrap().len(), before, "{case}");
        assert_eq!(placed_on(&world, ticket).as_deref(), Some("far-host"));
        assert_eq!(world.store.ticket(ticket).unwrap().host_mark, None);

        world.ask(&["ticket", "mark", &id, "host:lane-host", "--from-branch"]);
        let moved = last_event(&world, ticket, "placement.moved");
        assert!(
            moved["saved"].as_str().unwrap().starts_with(saved),
            "{case}: {moved}"
        );
        assert_eq!(placed_on(&world, ticket).as_deref(), Some("lane-host"));
    }
}

/// pipeline.md, D-640-1: a review or verify saves nothing, so the last job
/// a move needs a save after is the last other one; a save after a review,
/// in a record from before, is passed over.
#[test]
fn a_move_after_a_review_needs_only_the_save_after_the_build() {
    let world = two_hosts("move-reviewed", |text| text);
    for (n, saved_after_review) in [false, true].into_iter().enumerate() {
        let ticket = placed_far(&world, &format!("reviewed-{n}"));
        let build = ended_job(&world, ticket);
        wip(&world, ticket, "wip.saved", build);
        let run = world.store.start_run(ticket, "far-host").unwrap();
        let review = world.store.new_job(run, ticket, JobKind::Review).unwrap();
        let ended = world
            .store
            .finish_job(review.id, JobState::Succeeded, "approved", None);
        ended.unwrap();
        if saved_after_review {
            wip(&world, ticket, "wip.saved", review.id.0);
        }

        world.ask(&["ticket", "mark", &format!("t-{}", n + 1), "host:lane-host"]);

        let moved = last_event(&world, ticket, "placement.moved");
        assert_eq!(moved["saved"], format!("saved{build}"), "{moved}");
        assert!(moved.get("after_job").is_none(), "{moved}");
        assert_eq!(placed_on(&world, ticket).as_deref(), Some("lane-host"));
    }
}

/// The push step's success, as the conductor records it.
fn pushed(world: &World, ticket: TicketId) {
    let payload = json!({"commit": "pushed1"});
    world
        .store
        .append_event(ticket, "push.done", &payload)
        .unwrap();
}

/// t-396, D-396-1: a ticket whose wip saves all failed and whose branch was
/// never pushed moves with `--from-branch` as `saved: none`, giving up the
/// old host's worktree; the new host takes it and starts from main.
#[test]
fn a_move_with_every_save_failed_and_nothing_pushed_records_saved_none() {
    let mut world = two_hosts("move-nothing-pushed", |text| text);
    let a = placed_far(&world, "a");
    let first = ended_job(&world, a);
    wip(&world, a, "wip.failed", first);
    let last = ended_job(&world, a);
    wip(&world, a, "wip.failed", last);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], "none");
    assert_eq!(moved["after_job"], json!(last));
    assert!(!yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));
    assert!(world.store.held_by("run@far-host").unwrap().is_empty());
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a]);

    // The pass on the new host runs the ticket from a fresh claim; it does
    // not park for want of the old host's worktree.
    let after: Vec<_> = world
        .store
        .events(a)
        .unwrap()
        .into_iter()
        .skip_while(|event| event.name != "placement.moved")
        .map(|event| event.name)
        .collect();
    assert!(after.contains(&"claim.done".to_string()), "{after:?}");
    assert!(after.contains(&"build.done".to_string()), "{after:?}");
    assert!(!after.contains(&"parked".to_string()), "{after:?}");
}

/// t-396: a move with the branch pushed keeps today's behaviour:
/// `--from-branch` records `branch`, even with a newer save in the record.
#[test]
fn a_move_from_the_branch_with_the_branch_pushed_records_branch() {
    let world = two_hosts("move-pushed", |text| text);
    let a = placed_far(&world, "a");
    let first = ended_job(&world, a);
    pushed(&world, a);
    wip(&world, a, "wip.saved", first);
    let last = ended_job(&world, a);
    wip(&world, a, "wip.failed", last);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], "branch");
    assert_eq!(moved["after_job"], json!(last));
    assert!(yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));
}

/// D-396-1: job 1 saved, job 2's save failed, nothing pushed. The move
/// starts the new host from job 1's save and gives up job 2's work; that
/// save stands for a later move until another job ends.
#[test]
fn a_move_from_the_branch_with_only_an_older_save_starts_from_that_save() {
    let world = two_hosts("move-older-save", |text| text);
    let a = placed_far(&world, "a");
    let first = ended_job(&world, a);
    wip(&world, a, "wip.saved", first);
    let second = ended_job(&world, a);
    wip(&world, a, "wip.failed", second);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    let moved = last_event(&world, a, "placement.moved");
    assert_eq!(moved["saved"], format!("saved{first}"));
    assert_eq!(moved["after_job"], json!(second));
    // The new host starts from job 1's commit, which the move names: the
    // conductor locates with `Start::Commit` and resets a kept local branch.
    assert!(!yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));

    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    // Moving back records the same start, still carrying the job given up,
    // so the conductor resets the local branch this host kept.
    let back = last_event(&world, a, "placement.moved");
    assert_eq!(back["saved"], format!("saved{first}"));
    assert_eq!(back["after_job"], json!(second));

    // A job that ends after the move needs its own save.
    let third = ended_job(&world, a);
    wip(&world, a, "wip.failed", third);
    let error = refused(&world, &["ticket", "mark", "t-1", "host:lane-host"]);
    assert!(
        error.contains("failed (refused)") && error.contains("--from-branch"),
        "{error}"
    );
}

/// parks.md section 3: a move that gave the saved work up (`--from-branch`)
/// stays given up across a later move with no new save between; a save that
/// follows ends it.
#[test]
fn a_second_move_keeps_the_saved_work_given_up_until_a_new_save() {
    let world = two_hosts("move-twice", |text| text);
    let a = placed_far(&world, "a");
    let job = ended_job(&world, a);
    pushed(&world, a);
    wip(&world, a, "wip.saved", job);
    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    assert!(yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));

    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(last_event(&world, a, "placement.moved")["saved"], "branch");
    assert!(yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));

    // A job on the new host ends and saves: the next move carries that save.
    let next = ended_job(&world, a);
    wip(&world, a, "wip.saved", next);
    assert!(!yard::dispatcher::saved_given_up(
        &world.store.events(a).unwrap()
    ));
    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    assert_eq!(
        last_event(&world, a, "placement.moved")["saved"],
        format!("saved{next}")
    );
}

/// parks.md section 3: the give-up covers the jobs that had ended at the
/// move. A job that ends after it, with its save failed, is not given up:
/// the next move is refused unless `--from-branch` is given again.
#[test]
fn a_second_move_after_a_failed_save_of_a_later_job_is_refused() {
    let world = two_hosts("move-twice-failed", |text| text);
    let a = placed_far(&world, "a");
    let job = ended_job(&world, a);
    pushed(&world, a);
    wip(&world, a, "wip.saved", job);
    world.ask(&["ticket", "mark", "t-1", "host:lane-host", "--from-branch"]);
    assert_eq!(
        last_event(&world, a, "placement.moved")["after_job"],
        json!(job)
    );

    let next = ended_job(&world, a);
    wip(&world, a, "wip.failed", next);
    let before = world.store.events(a).unwrap().len();
    let error = refused(&world, &["ticket", "mark", "t-1", "host:far-host"]);
    assert!(
        error.contains("failed (refused)") && error.contains("--from-branch"),
        "{error}"
    );
    assert_eq!(world.store.events(a).unwrap().len(), before);

    world.ask(&["ticket", "mark", "t-1", "host:far-host", "--from-branch"]);
    assert_eq!(last_event(&world, a, "placement.moved")["saved"], "branch");
}

/// parks.md section 3, "The old host": a ticket moved off a host is one the
/// host's registration removes the worktree of, until it is placed there
/// again.
#[test]
fn a_ticket_moved_off_a_host_is_listed_for_its_worktree_to_go_until_it_moves_back() {
    use yard::service::hosts::moved_from;
    let world = two_hosts("move-cleanup", |text| text);
    let a = placed_far(&world, "a");
    assert_eq!(moved_from(&world.store, "far-host").unwrap(), []);

    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    assert_eq!(moved_from(&world.store, "far-host").unwrap(), [a]);
    assert_eq!(moved_from(&world.store, "lane-host").unwrap(), []);
    // Moved, not closed: the ticket stays open.
    assert_eq!(
        world.store.ticket(a).unwrap().state,
        yard::store::TicketState::Open
    );

    world.ask(&["ticket", "mark", "t-1", "host:far-host"]);
    assert_eq!(moved_from(&world.store, "far-host").unwrap(), []);
    assert_eq!(moved_from(&world.store, "lane-host").unwrap(), [a]);
}

/// A move decided on a placement that another move has since changed is
/// refused and writes nothing: two moves of one ticket do not both stand.
#[test]
fn a_move_from_a_host_the_ticket_has_left_is_refused() {
    let world = two_hosts("move-stale", |text| text);
    let a = placed_far(&world, "a");
    world.ask(&["ticket", "mark", "t-1", "host:lane-host"]);
    let before = world.store.events(a).unwrap().len();

    // The second move read `far-host` as the source before the first
    // committed.
    let error = world
        .store
        .move_placement(a, "far-host", "lane-host", "admin", false)
        .unwrap_err()
        .to_string();
    assert!(error.contains("placed on lane-host now"), "{error}");
    assert_eq!(world.store.events(a).unwrap().len(), before);
}

/// parks.md section 3: a ticket whose job has not ended is not moved, nor
/// one parked `workflow_edit`, whose held commit is on the old host
/// (D-199-1).
#[test]
fn a_move_is_refused_while_a_job_runs_and_for_a_workflow_edit_park() {
    let world = two_hosts("move-refused", |text| text);
    let a = placed_far(&world, "a");
    let run = world.store.start_run(a, "far-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let error = refused(&world, &["ticket", "mark", "t-1", "host:lane-host"]);
    assert!(
        error.contains(&format!("job {} has not ended", job.id.0))
            && error.contains("yard job cancel"),
        "{error}"
    );
    assert_eq!(placed_on(&world, a).as_deref(), Some("far-host"));

    let b = placed_far(&world, "b");
    park(&world, b, "workflow_edit");
    let error = refused(
        &world,
        &["ticket", "mark", "t-2", "host:lane-host", "--from-branch"],
    );
    assert!(
        error.contains("parked workflow_edit") && error.contains("yard park bundle t-2"),
        "{error}"
    );
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
}

/// move.md section 9: `yard ticket mark <id> not-harness:<name>` refuses a
/// name no list entry carries, sets and clears the mark on one ticket, and
/// `--clear not-harness:<name> --all <repo>` removes it from every ticket
/// of that repo and no other.
#[test]
fn ticket_mark_not_harness_sets_clears_and_clears_a_whole_repo() {
    let world = World::with("not-harness-mark", |text| {
        text.replacen(
            "normal = [{ model = \"model-a\", family = \"family-a\" }]",
            "normal = [{ model = \"model-a\", family = \"family-a\", harness = \"fiber\" }]",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let elsewhere = NewTicket {
        github_issue: None,
        repo: "example/other".to_string(),
        title: "elsewhere".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let other = world.store.new_ticket(&elsewhere).unwrap().id;
    let marks = |id| world.store.ticket(id).unwrap().not_harness;
    for (args, why) in [
        (
            &["ticket", "mark", "t-1", "not-harness:codex"][..],
            "no model list entry has harness codex",
        ),
        (&["ticket", "mark", "t-1", "not-harness:"], "is not a mark"),
        (
            &[
                "ticket",
                "mark",
                "t-1",
                "host",
                "--all",
                "example/widgets",
                "--clear",
            ],
            "--all <repo> takes the mark alone",
        ),
        (
            &[
                "ticket",
                "mark",
                "host",
                "--clear",
                "--all",
                "example/widgets",
            ],
            "--all clears a not-harness:<name> mark only",
        ),
    ] {
        let error = refused(&world, args);
        assert!(error.contains(why), "{args:?}: {error}");
    }
    assert!(marks(a).is_empty());

    let marked = world.ask(&["ticket", "mark", "t-1", "not-harness:fiber"]);
    assert!(
        marked.text.contains("t-1 marked not-harness:fiber"),
        "{}",
        marked.text
    );
    assert_eq!(marks(a), ["fiber"]);
    let shown = world.ask(&["ticket", "show", "t-1"]);
    assert_eq!(shown.value["not_harness"], serde_json::json!(["fiber"]));
    assert!(
        shown.text.contains("marked: not-harness:fiber"),
        "{}",
        shown.text
    );
    world.ask(&["ticket", "mark", "t-1", "not-harness:fiber", "--clear"]);
    assert!(marks(a).is_empty());

    for id in [a, b, other] {
        world
            .store
            .set_not_harness(id, "fiber", false, "surveyor")
            .unwrap();
    }
    let cleared = world.ask(&[
        "ticket",
        "mark",
        "--clear",
        "not-harness:fiber",
        "--all",
        "example/widgets",
    ]);
    assert_eq!(cleared.value["cleared"], serde_json::json!(["t-1", "t-2"]));
    assert!(marks(a).is_empty() && marks(b).is_empty());
    assert_eq!(marks(other), ["fiber"]);
}

#[test]
fn a_ticket_whose_repo_is_not_configured_is_logged_once_and_listed_as_unplaced() {
    let mut world = World::new("unconfigured");
    let lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = lines.clone();
    world
        .dispatcher
        .log_unplaced_to(move |line| sink.lock().unwrap().push(line.to_string()));
    // Filed before its repo left the config; `yard ticket new` refuses it now.
    let new = NewTicket {
        github_issue: None,
        repo: "example/gone".to_string(),
        title: "Orphan".to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    let orphan = world.store.new_ticket(&new).unwrap().id;

    assert_eq!(world.tick(), []);
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    let why = "repo example/gone is not in the config";
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/gone", "why": why}])
    );
    assert!(
        status
            .text
            .contains(&format!("unplaced: t-1 (example/gone): {why}")),
        "{}",
        status.text
    );
    // Two ticks, one line.
    assert_eq!(
        *lines.lock().unwrap(),
        [format!(
            "yardd: {orphan} (example/gone) is placed nowhere: {why}"
        )]
    );
}

#[test]
fn a_repo_no_host_serves_launches_nowhere_and_shows_as_unplaced() {
    // Both hosts run through workers; neither lists the ticket's repo.
    let mut world = two_hosts("unserved", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/other"]);
    let a = world.ticket("a", TicketKind::Task);

    assert_eq!(world.tick(), []);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, a), None);
    let status = world.ask(&["status"]);
    let why = "no connected host lists example/widgets";
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
    assert!(status.text.contains("unplaced: t-1"), "{}", status.text);
    // A worker host that never connected is down, since no time.
    let hosts = status.value["hosts"].as_array().unwrap();
    assert_eq!(hosts[0]["name"], "lane-host");
    assert_eq!(hosts[0]["connected"], false);
    assert_eq!(hosts[0]["down_since"], json!(null));

    // `yard run --host` on a host that does not list the repo is refused,
    // naming both.
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-1", "--host", "far-host"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a run on a host without the repo started");
    };
    assert!(
        refused.contains("far-host does not list example/widgets"),
        "{refused}"
    );
}

#[test]
fn a_ticket_pinned_to_a_host_that_no_longer_lists_its_repo_is_refused_and_unplaced() {
    let mut world = two_hosts("pinned-unserved", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    // Neither worker lists the repo now; b was placed on far-host earlier.
    let _far = fake_worker(&world.shared, "far-host", &["example/other"]);
    let _lane = fake_worker(&world.shared, "lane-host", &["example/other"]);
    let b = world.ticket("b", TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world.store.append_event(b, "placed", &payload).unwrap();

    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    let why = "no connected host lists example/widgets";
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-1", "--host", "far-host"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a run on a pinned host without the repo started");
    };
    assert!(
        refused.contains("far-host does not list example/widgets"),
        "{refused}"
    );
}

/// Both hosts through workers: far-host's connected and lists only
/// `example/other`; lane-host's never connected.
fn no_host_lists_widgets(name: &str) -> (World, std::net::TcpStream) {
    let world = two_hosts(name, |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let far = fake_worker(&world.shared, "far-host", &["example/other"]);
    (world, far)
}

#[test]
fn a_close_of_a_placed_ticket_runs_on_its_host_though_no_host_lists_its_repo() {
    let (mut world, _far) = no_host_lists_widgets("close-placed");
    let a = world.ticket("a", TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.ask(&["status"]).value["unplaced"], json!([]));
}

#[test]
fn a_paused_tick_still_lists_the_unplaced_tickets() {
    let (mut world, _far) = no_host_lists_widgets("paused-unplaced");
    world.ask(&["pause"]);
    world.ticket("a", TicketKind::Task);

    assert_eq!(world.tick(), []);
    let why = "no connected host lists example/widgets";
    assert_eq!(
        world.ask(&["status"]).value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
}

#[test]
fn a_ticket_placed_on_a_host_gone_from_the_config_waits_and_never_runs_here() {
    // lane-host runs in yardd and lists every repo; gone-host left yard.toml
    // after a was placed there, and a's close was requested.
    let mut world = two_hosts("gone-host", |text| text);
    let a = world.ticket("a", TicketKind::Task);
    let payload = json!({"host": "gone-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(world.tick(), []);
    assert_eq!(world.tick(), []);
    let why = "t-1 is placed on gone-host, which is not in [hosts]: it waits until it is";
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets", "why": why}])
    );
    assert!(status.text.contains(why), "{}", status.text);
    let request = Request {
        command: Cli::try_parse_from(["yard", "--config", "c", "run", "t-1"])
            .unwrap()
            .command,
        stdin: String::new(),
        token: None,
    };
    let Response::Error(refused) = world.server().answer(&request) else {
        panic!("a ticket placed on a host gone from the config ran here");
    };
    assert!(refused.contains(why), "{refused}");
}

#[test]
fn a_ticket_with_a_live_claim_on_a_host_gone_from_the_config_is_unplaced() {
    // a holds a live claim on gone-host and is neither ready nor closing;
    // b is placed there and blocked by c.
    let mut world = two_hosts("gone-host-claimed", |text| text);
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    let payload = json!({"host": "gone-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.store.append_event(b, "placed", &payload).unwrap();
    world
        .store
        .claim(a, "run@gone-host", Duration::from_secs(3600))
        .unwrap();
    world.store.block(b, c).unwrap();

    world.tick();
    let unplaced = world.ask(&["status"]).value["unplaced"].clone();
    let ids: Vec<&str> = unplaced
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["ticket"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["t-1", "t-2"], "{unplaced}");
}

#[test]
fn a_connected_worker_that_has_sent_no_capacity_has_no_caps_until_it_does() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("no-capacity-yet", |text| text);
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    let caps = || {
        yard::dispatcher::apply_caps(&world.store, world.config(), &world.shared, "far-host")
            .unwrap()
    };
    assert_eq!(
        caps(),
        Caps {
            lanes: 0,
            builds: 0
        }
    );
    assert_eq!(world.shared.slots("far-host").cap(), 0);
    connection.receive(Message::Capacity {
        lanes: Some(1),
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    assert_eq!(
        caps(),
        Caps {
            lanes: 1,
            builds: 1
        }
    );
}

/// Identities ticket 17: a cap over a worker's `capacity` is kept as asked
/// but takes effect at the capacity, and `yard caps` prints both.
#[test]
fn a_cap_over_a_workers_capacity_takes_effect_at_the_capacity() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let mut world = two_hosts("cap-over-capacity", |text| text);
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    connection.receive(Message::Capacity {
        lanes: Some(2),
        builds: Some(3),
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    assert!(world.shared.workers.insert(connection));

    let raised = world.ask(&[
        "caps", "--host", "far-host", "--lanes", "9", "--builds", "9",
    ]);

    assert_eq!(
        raised.text,
        "far-host: lanes 9, builds 9, jobs 2; in effect lanes 2, builds 3, jobs 2: the host's ceiling"
    );
    assert_eq!(
        world.store.caps("far-host").unwrap(),
        Some(Caps {
            lanes: 9,
            builds: 9
        })
    );
    assert_eq!(world.shared.slots("far-host").cap(), 3);
    // Work placed on the host: three tickets, and the host runs two.
    world.pending_ci();
    let placed = json!({"host": "far-host"});
    let tickets = ["a", "b", "c"].map(|title| {
        let id = world.ticket(title, TicketKind::Task);
        world.store.append_event(id, "placed", &placed).unwrap();
        id
    });
    let started = world.tick();
    assert_eq!(
        started,
        tickets[..2],
        "the host runs more than its capacity"
    );
    assert_eq!(
        world.store.held_by("run@far-host").unwrap(),
        tickets[..2],
        "a third lane started on the host"
    );
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), tickets[..2]);
    // Lowered under the capacity, the asked cap is the one in effect.
    let lowered = world.ask(&["caps", "--host", "far-host", "--lanes", "1"]);
    assert_eq!(
        lowered.text,
        "far-host: lanes 1, builds 9, jobs 1; in effect lanes 1, builds 3, jobs 1: the host's ceiling"
    );
    let unknown = world.server().answer(&Request {
        command: Cli::try_parse_from([
            "yard", "--config", "c", "caps", "--host", "nowhere", "--lanes", "1",
        ])
        .unwrap()
        .command,
        stdin: String::new(),
        token: None,
    });
    assert!(
        matches!(unknown, Response::Error(ref error) if error.contains("nowhere")),
        "{unknown:?}"
    );
}

#[test]
fn a_build_waits_for_the_first_capacity_of_a_worker_that_connected_between_jobs() {
    use yard::ports::job_runner::remote::Connection;
    let peer = Mutex::new(None);
    let started = pass_with_change_before_the_build(
        "no-capacity-between",
        |_| (),
        |shared, ()| {
            let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let far = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
            let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
            assert!(shared.workers.insert(connection));
            *peer.lock().unwrap() = Some(far);
        },
    );
    assert_eq!(started.0, [JobKind::Questions]);
}

#[test]
fn a_close_runs_though_its_hosts_lane_ceiling_fell_to_zero() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let mut world = two_hosts("close-no-lane", |text| text);
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    connection.receive(Message::Capacity {
        lanes: Some(0),
        builds: None,
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    assert!(world.shared.workers.insert(connection));
    let a = world.ticket("a", TicketKind::Task);
    let payload = json!({"host": "far-host"});
    world.store.append_event(a, "placed", &payload).unwrap();
    world.ask(&[
        "ticket", "close", "t-1", "--note", "dup", "--by", "surveyor",
    ]);

    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn a_pass_sets_its_hosts_own_build_cap_not_the_first_hosts_or_the_last_ticks() {
    // The first cap `Shared` was given is lane-host's, 1; far-host's own is 3.
    let world = two_hosts("pass-cap", |text| {
        text.replacen(
            "builds = 1\nworker_token = \"keys/far",
            "builds = 3\nworker_token = \"keys/far",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.shared.slots("far-host").cap(), 1);
    let store = Store::open(&world.config().database, world.clock.clone()).unwrap();
    let github = world.lanes.github.lock().unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    let git = world.lanes.git.lock().unwrap();
    let ports = Ports {
        store: &store,
        github: &*github,
        jobs: &*jobs,
        git: &*git,
    };
    run_pass(ports, world.config(), &world.shared, "far-host", a).unwrap();
    assert_eq!(world.shared.slots("far-host").cap(), 3);
    assert_eq!(world.shared.slots("lane-host").cap(), 1);
}

/// The fakes' runner, which runs `then` once, when the first job's result
/// is read: between that job and the pass's next, with no tick between.
struct AfterFirstJob<'a> {
    jobs: &'a FakeJobRunner,
    then: Mutex<Option<Box<dyn FnOnce() + 'a>>>,
}

impl JobRunner for AfterFirstJob<'_> {
    fn pick(&self, spec: &JobSpec) -> Option<yard::ports::job_runner::Pick> {
        self.jobs.pick(spec)
    }
    fn start(
        &self,
        key: &str,
        spec: &JobSpec,
    ) -> Result<yard::ports::job_runner::JobHandle, yard::ports::PortError> {
        self.jobs.start(key, spec)
    }
    fn find(
        &self,
        key: &str,
    ) -> Result<Option<yard::ports::job_runner::JobHandle>, yard::ports::PortError> {
        self.jobs.find(key)
    }
    fn stop(&self, key: &str) -> Result<(), yard::ports::PortError> {
        self.jobs.stop(key)
    }
    fn wait(
        &self,
        job: &yard::ports::job_runner::JobHandle,
    ) -> Result<JobState, yard::ports::PortError> {
        self.jobs.wait(job)
    }
    fn result(
        &self,
        job: &yard::ports::job_runner::JobHandle,
    ) -> Result<yard::ports::job_runner::JobResult, yard::ports::PortError> {
        let result = self.jobs.result(job);
        if let Some(then) = self.then.lock().unwrap().take() {
            then();
        }
        result
    }
}

/// A worker connection for `host` in `shared` whose `capacity` gives
/// `builds` as its ceiling, inserted as the listener would but without the
/// listener applying it to the host's slots. The peer end is returned.
fn worker_with_ceiling(
    shared: &Shared,
    host: &str,
    builds: Option<u32>,
) -> (
    Arc<yard::ports::job_runner::remote::Connection>,
    std::net::TcpStream,
) {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new(host, tcp.accept().unwrap().0));
    connection.receive(Message::Capacity {
        lanes: None,
        builds,
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    assert!(shared.workers.insert(connection.clone()));
    (connection, peer)
}

/// Run one pass over a new ticket on far-host, whose configured build cap
/// is 2 and one of whose slots another pass holds. `before` runs before the
/// pass and `between` after its first job, the questions job, and before its
/// build and check, with no tick between. The kinds of the jobs it started,
/// and the pass's outcome.
fn pass_with_change_before_the_build<T>(
    name: &str,
    before: impl FnOnce(&Shared) -> T,
    between: impl FnOnce(&Shared, &T),
) -> (Vec<JobKind>, String) {
    // A short lease, so a build queued for a slot gives up in a second.
    let world = two_hosts(name, |text| {
        text.replacen("lease_secs = 7200\n", "lease_secs = 2\n", 1)
            .replacen(
                "builds = 1\nworker_token = \"keys/far",
                "builds = 2\nworker_token = \"keys/far",
                1,
            )
    });
    let a = world.ticket("a", TicketKind::Task);
    world.shared.slots("far-host").reserve("another-pass", None);
    let kept = before(&world.shared);
    let store = Store::open(&world.config().database, world.clock.clone()).unwrap();
    let github = world.lanes.github.lock().unwrap();
    let fakes = world.lanes.jobs.lock().unwrap();
    let git = world.lanes.git.lock().unwrap();
    let jobs = AfterFirstJob {
        jobs: &fakes,
        then: Mutex::new(Some(Box::new(|| between(&world.shared, &kept)))),
    };
    let ports = Ports {
        store: &store,
        github: &*github,
        jobs: &jobs,
        git: &*git,
    };
    let report = run_pass(ports, world.config(), &world.shared, "far-host", a).unwrap();
    let kinds = fakes.started().into_iter().map(|spec| spec.kind).collect();
    (kinds, format!("{:?}", report.outcome))
}

#[test]
fn a_build_ceiling_lowered_between_ticks_holds_for_the_next_build_a_running_pass_takes() {
    let started = pass_with_change_before_the_build(
        "lowered",
        |shared| worker_with_ceiling(shared, "far-host", None),
        |_, (connection, _)| {
            // The worker lowers its ceiling to 1, the slot another pass holds.
            connection.receive(yard::worker::protocol::Message::Capacity {
                lanes: None,
                builds: Some(1),
                jobs: None,
                repos: vec!["example/widgets".to_string()],
                only_marked: false,
                refuse_harness: Vec::new(),
                check_env: Vec::new(),
                test_threads: None,
            });
        },
    );
    // A build job takes no slot; the check after it is queued, not started.
    let (started, outcome) = started;
    assert_eq!(started, [JobKind::Questions, JobKind::Build]);
    assert!(outcome.contains("Held"), "{outcome}");
}

#[test]
fn a_newly_connected_hosts_own_build_ceiling_holds_for_the_next_build_taken() {
    let peer = Mutex::new(None);
    let started = pass_with_change_before_the_build(
        "connected",
        |_| (),
        |shared, ()| {
            let (_, connected) = worker_with_ceiling(shared, "far-host", Some(1));
            *peer.lock().unwrap() = Some(connected);
        },
    );
    assert!(peer.lock().unwrap().is_some());
    // A build job takes no slot; the check after it is queued, not started.
    let (started, outcome) = started;
    assert_eq!(started, [JobKind::Questions, JobKind::Build]);
    assert!(outcome.contains("Held"), "{outcome}");
}

#[test]
fn a_pass_that_dies_after_its_worktree_runs_again_on_that_host_and_reuses_it() {
    let mut world = two_hosts("dies", |text| {
        text.replacen("lanes = 1\n", "lanes = 2\n", 1)
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    // lane-host is busy with a, so b goes to far-host, and dies there after
    // its worktree is made.
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .set_caps(
            "lane-host",
            Caps {
                lanes: 1,
                builds: 1,
            },
        )
        .unwrap();
    assert_eq!(world.tick(), [a]);
    let b = world.ticket("b", TicketKind::Task);
    world.lanes.git.lock().unwrap().fail_next_merge_main();
    assert_eq!(world.tick(), [b]);
    let names: Vec<String> = world
        .store
        .events(b)
        .unwrap()
        .into_iter()
        .map(|e| e.name)
        .collect();
    assert_eq!(names, ["placed"]);
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
    assert_eq!(world.lanes.git.lock().unwrap().worktree_calls(), 2);
    // Made once: a's and b's, none made again by the second pass.
    assert_eq!(world.lanes.git.lock().unwrap().worktrees_made(), 2);

    // a is done with lane-host's lane; b's claim lapses. b runs again on
    // far-host though lane-host now has the lane free.
    world
        .store
        .set_caps(
            "lane-host",
            Caps {
                lanes: 2,
                builds: 1,
            },
        )
        .unwrap();
    world
        .clock
        .advance(world.config().lease() + Duration::from_secs(1));
    world.tick();
    let events = world.store.events(b).unwrap();
    let claimed = events.iter().find(|e| e.name == "claim.done").unwrap();
    assert_eq!(claimed.payload["holder"], "run@far-host");
    // One `placed`: the second pass found the host already in the record.
    assert_eq!(events.iter().filter(|e| e.name == "placed").count(), 1);
    let worktree = &claimed.payload["worktree"]["path"];
    let first = yard::ports::git::fake::located(b);
    assert_eq!(worktree, &json!(first.path));
    // The second pass found b's worktree: it was made once and not removed.
    let git = world.lanes.git.lock().unwrap();
    assert_eq!(git.worktree_calls(), 3);
    assert_eq!(git.worktrees_made(), 2);
    assert!(git.removed().is_empty());
}

#[test]
fn a_hosts_caps_are_the_lower_of_yardds_and_its_workers_ceiling() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("ceiling", |text| {
        text.replacen("lanes = 1\n", "lanes = 2\n", 1)
    });
    let caps = |host: &str| {
        yard::dispatcher::caps(&world.store, world.config(), &world.shared, host).unwrap()
    };
    // No worker yet: the config's.
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 1,
            builds: 1
        }
    );
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    let ceiling = |lanes, builds| Message::Capacity {
        lanes,
        builds,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    };
    connection.receive(ceiling(Some(0), None));
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 0,
            builds: 1
        }
    );
    // A ceiling above yardd's cap leaves it; flywheel's cap in the store
    // counts as yardd's.
    connection.receive(ceiling(Some(5), Some(5)));
    world
        .store
        .set_caps(
            "far-host",
            Caps {
                lanes: 3,
                builds: 2,
            },
        )
        .unwrap();
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 3,
            builds: 2
        }
    );
    connection.receive(ceiling(Some(2), Some(1)));
    assert_eq!(
        caps("far-host"),
        Caps {
            lanes: 2,
            builds: 1
        }
    );
    assert_eq!(
        caps("lane-host"),
        Caps {
            lanes: 2,
            builds: 1
        }
    );
}

#[test]
fn gh_token_is_refused_for_another_repo_than_the_lane_s_the_review_worker_and_a_role() {
    let world = World::new("gh-token-refusals");
    world.store.trust_reviews("admin").unwrap();
    let ticket = world.ticket("T", TicketKind::Task);
    let token = |identity: &str| {
        issued(ask_as(
            &world,
            &["token", "issue", "--identity", identity],
            own(),
            None,
        ))
    };
    let refused = |args: &[&str], token: &str| match ask_as(&world, args, own() + 1, Some(token)) {
        Response::Error(error) => error,
        Response::Ok(output) => panic!("{args:?} answered {}", output.value),
    };
    // yardd mints lane tokens at launch; this test puts one in the store.
    let lane = "yard_lane_test".to_string();
    let new = yard::store::NewToken {
        identity: format!("lane:{ticket}"),
        hash: yard::service::actor::hash(&lane),
        scope: serde_json::json!({}),
        bind_uid: None,
        ticket: Some(ticket),
        claim_gen: None,
        expires_at: None,
    };
    world.store.issue_token(&new, "admin").unwrap();
    let other = refused(&["gh-token", "--repo", "example/other"], &lane);
    assert!(other.contains("other than its ticket's"), "{other}");
    let review = refused(
        &["gh-token", "--repo", "example/widgets"],
        &token("worker:review"),
    );
    assert!(review.contains("worker:review may not"), "{review}");
    // Identities 21: the review worker's token is granted from the receipt
    // of the job it names, for that job's repo only, until the job ends.
    let review_token = token("worker:review");
    let run = world.store.start_run(ticket, "lane-host").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Review).unwrap();
    let head = yard::types::CommitSha("c1".to_string());
    let nonce = world.store.order_review(&job.key, &head).unwrap();
    let asked = [
        "gh-token",
        "--repo",
        "example/widgets",
        "--job",
        job.key.as_str(),
    ];
    let unreceipted = refused(&asked, &review_token);
    assert!(
        unreceipted.contains("worker:review may not"),
        "{unreceipted}"
    );
    let answer = yard::store::ReviewAnswer {
        key: job.key.clone(),
        nonce,
        head: head.0.clone(),
    };
    let how = yard::store::ReceiptAnswer::Started;
    world
        .store
        .record_receipt(&answer, how, "worker:review@test", 1)
        .unwrap()
        .unwrap();
    let elsewhere = [
        "gh-token",
        "--repo",
        "example/other",
        "--job",
        job.key.as_str(),
    ];
    refused(&elsewhere, &review_token);
    // Admitted: this world has no App key to mint with, which is the only
    // thing that stops it.
    let Response::Error(minting) = ask_as(&world, &asked, own() + 1, Some(&review_token)) else {
        panic!("minted with no App key");
    };
    assert!(minting.contains("the key for the agents App"), "{minting}");
    world
        .store
        .finish_job(
            job.id,
            yard::ports::job_runner::JobState::Succeeded,
            "",
            None,
        )
        .unwrap();
    let ended = refused(&asked, &review_token);
    assert!(ended.contains("worker:review may not"), "{ended}");
    let surveyor = issued(ask_as(
        &world,
        &[
            "token",
            "issue",
            "--identity",
            "role:surveyor",
            "--bind-uid",
            &(own() + 1).to_string(),
        ],
        own(),
        None,
    ));
    let role = refused(&["gh-token", "--repo", "example/widgets"], &surveyor);
    assert!(role.contains("surveyor may not"), "{role}");
    // Admin may ask for any repo the config names, and no other.
    let Response::Error(unknown) = ask_as(
        &world,
        &["gh-token", "--repo", "example/other"],
        own(),
        None,
    ) else {
        panic!("a token for a repo yard does not serve");
    };
    assert!(unknown.contains("not a repo yard serves"), "{unknown}");
    // Every request above, the ones admission refused too, left one row with
    // its actor, repo and outcome.
    let rows: Vec<_> = world
        .store
        .github_calls(yard::types::Timestamp(0))
        .unwrap()
        .into_iter()
        .map(|(_, call)| (call.actor.unwrap(), call.route, call.outcome.unwrap()))
        .collect();
    let row =
        |actor: String, repo: &str, outcome: &str| (actor, repo.to_string(), outcome.to_string());
    assert_eq!(
        rows,
        [
            row(format!("lane:{ticket}"), "example/other", "refused"),
            row("worker:review".to_string(), "example/widgets", "refused"),
            row("worker:review".to_string(), "example/widgets", "refused"),
            row("worker:review".to_string(), "example/other", "refused"),
            row(
                "worker:review".to_string(),
                "example/widgets",
                "github_error"
            ),
            row("worker:review".to_string(), "example/widgets", "refused"),
            row("surveyor".to_string(), "example/widgets", "refused"),
            row("admin".to_string(), "example/other", "unconfigured"),
        ]
    );
}

/// A request `yard run <args>` as yardd's server answers it.
fn run_request(world: &World, args: &[&str]) -> Response {
    let args: Vec<&str> = ["yard", "--config", "c", "run"]
        .into_iter()
        .chain(args.iter().copied())
        .collect();
    let request = Request {
        command: Cli::try_parse_from(args).unwrap().command,
        stdin: String::new(),
        token: None,
    };
    world.server().answer(&request)
}

/// A job whose stop is tried again after a restart runs on the host its
/// ticket is placed on, so status and admission count it there.
#[test]
fn a_stop_tried_again_counts_on_the_tickets_placed_host() {
    let mut world = two_hosts("stop-again-host", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(a, "placed", &json!({"host": "far-host"}))
        .unwrap();
    world.shared.lock().unstopped.insert("job-1".to_string(), a);
    // Paused, so no pass over the ticket sets its host: only the retry does.
    world.shared.lock().paused = true;
    world.tick();
    assert_eq!(
        world.shared.lock().on_host.get(&a).map(String::as_str),
        Some("far-host")
    );
}

/// `--holder` is judged against the host `admit` runs the ticket on: the one
/// it is placed on when `--host` is omitted.
#[test]
fn run_holder_is_judged_against_the_placed_host() {
    let world = two_hosts("holder-placed", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(a, "placed", &json!({"host": "far-host"}))
        .unwrap();
    let Response::Error(refused) = run_request(&world, &["t-1", "--holder", "run@lane-host"])
    else {
        panic!("a run as the wrong holder started");
    };
    assert!(
        refused.contains("yardd runs passes on far-host as run@far-host"),
        "{refused}"
    );
    let answer = run_request(&world, &["t-1", "--holder", "run@far-host"]);
    if let Response::Error(refused) = answer {
        assert!(!refused.contains("yardd runs passes on"), "{refused}");
    }
}

/// A pass running on one host counts there only, whichever host holds the
/// claim: admission and placement charge it to the running host, and status
/// counts it once.
#[test]
fn a_pass_running_on_another_host_than_its_claim_counts_on_the_running_host() {
    let world = two_hosts("claim-elsewhere", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    {
        let mut state = world.shared.lock();
        state.running.insert(a);
        state.on_host.insert(a, "far-host".to_string());
    }
    let config = world.config();
    let flying = yard::dispatcher::in_flight(&world.store, config, &world.shared, None).unwrap();
    let hosts: Vec<&str> = flying.iter().map(|(host, _)| host.as_str()).collect();
    assert_eq!(hosts, ["far-host"]);
    let counted = |host: &str| {
        let lanes =
            yard::dispatcher::host_lanes(&world.store, config, &world.shared, host).unwrap();
        lanes.taking.len() + lanes.held_parked.len()
    };
    assert_eq!((counted("lane-host"), counted("far-host")), (0, 1));
}

/// A ready ticket in retry backoff whose repo no connected host lists is
/// still unplaced.
#[test]
fn a_ticket_in_backoff_is_unplaced_when_no_host_lists_its_repo() {
    let mut world = two_hosts("backoff-unplaced", |text| {
        text.replacen(
            "builds = 1\n",
            "builds = 1\nworker_token = \"keys/lane.token\"\n",
            1,
        )
    });
    let _far = fake_worker(&world.shared, "far-host", &["example/other"]);
    let a = world.ticket("a", TicketKind::Task);
    world
        .shared
        .lock()
        .not_before
        .insert(a, Duration::from_secs(1 << 30));
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["unplaced"],
        json!([{"ticket": "t-1", "repo": "example/widgets",
                "why": "no connected host lists example/widgets"}])
    );
}

/// A lane's token is refused a placement; any other configured role places
/// a thread out of a stream, and the event names it.
#[test]
fn a_lane_token_is_refused_placing_a_thread_and_a_non_keeper_role_places_it() {
    let world = enforcing("on-place", "on");
    let a = world.ticket("a", TicketKind::Task);
    let ok = |role: &str, args: &[&str]| {
        let token = role_token(&world, role);
        match ask_as(&world, args, role_uid(), Some(&token)) {
            Response::Ok(output) => output,
            Response::Error(error) => panic!("{args:?}: {error}"),
        }
    };
    ok(
        "flywheel",
        &[
            "work", "open", "--name", "Console", "--slug", "console", "--scope", "S", "--by",
            "flywheel",
        ],
    );
    ok(
        "surveyor",
        &[
            "work", "open", "--name", "Flakes", "--slug", "flakes", "--scope", "S", "--stream",
            "--keeper", "flywheel", "--by", "surveyor",
        ],
    );
    let root = ok(
        "flywheel",
        &[
            "post", "--from", "flywheel", "--to", "owner", "--kind", "note", "--text", "hi",
            "--work", "flakes", "--key", "t::a",
        ],
    )
    .value["id"]
        .as_i64()
        .unwrap()
        .to_string();
    let place =
        |by: &str| ["topic", "place", &root, "--work", "console", "--by", by].map(String::from);
    let lane = lane_token(&world, a);
    for by in ["flywheel", "switchyard", "surveyor"] {
        let args = place(by);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let error = refusal(ask_as(&world, &args, own() + 3, Some(&lane)));
        assert!(error.contains("only a role or the owner"), "{error}");
    }
    assert_eq!(
        world
            .store
            .work_of(root.parse().unwrap())
            .unwrap()
            .unwrap()
            .slug,
        "flakes"
    );

    let token = role_token(&world, "switchyard");
    let args = place("switchyard");
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let Response::Ok(placed) = ask_as(&world, &args, role_uid(), Some(&token)) else {
        panic!("a role places")
    };
    assert_eq!(placed.text, "Moved from Flakes to Console by switchyard");
}

/// roles.md sections 4 and 9: a role marks a miss on its own post with its
/// own token, recorded with itself as `by`, which the per-day counts split
/// from the misses others mark.
#[test]
fn under_on_a_role_marks_a_miss_on_its_own_post_with_its_own_token() {
    let world = enforcing("on-own-miss", "on");
    let post = world
        .store
        .new_post(&yard::store::NewPost {
            sender: "surveyor".to_string(),
            addressee: Some("owner".to_string()),
            kind: yard::store::PostKind::Note,
            ticket: None,
            reply_to: None,
            body: "t-4 is done".to_string(),
        })
        .unwrap();
    let surveyor = role_token(&world, "surveyor");
    let id = format!("P-{}", post.id);
    let args = ["miss", &id, "--kind", "commitment", "--why", "it was not"];
    let marked = ask_as(&world, &args, role_uid(), Some(&surveyor));
    assert!(matches!(marked, Response::Ok(_)), "{marked:?}");
    let others = ["miss", &id, "--kind", "context", "--why", "missed t-3"];
    let marked = ask_as(&world, &others, own(), None);
    assert!(matches!(marked, Response::Ok(_)), "{marked:?}");
    let [day] = world
        .store
        .miss_days("surveyor", yard::types::Timestamp(0))
        .unwrap()
        .try_into()
        .unwrap();
    assert_eq!((day.misses_by_role, day.misses_by_others), (1, 1));
}

/// Roles ticket R6, D-170-1: a post written with a running activation's
/// token is stamped with that activation, and `yard activation cost`
/// counts the role's stamped notes that reply to nothing.
#[test]
fn a_post_with_an_activation_token_is_stamped_and_counted_as_an_unprompted_note() {
    let charter = hermetic::temp_path("stamp-charter.md");
    std::fs::write(&charter, "# Coordinator\n\nCoordinate.\n").unwrap();
    let world = enforcing_with(
        "stamp",
        &format!(
            "\n[roles.coordinator]\ncharter = {:?}\nmax_tokens_per_day = 1000000\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
            charter.display().to_string()
        ),
    );
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let surveyor = role_token(&world, "surveyor");
    let args = [
        "post", "--from", "surveyor", "--to", "owner", "--kind", "note", "--text", "look",
    ];
    let Response::Ok(root) = ask_as(&world, &args, role_uid(), Some(&surveyor)) else {
        panic!("the topic was not opened");
    };
    let subject = yard::store::Subject::parse(&format!("post:{}", root.text)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        model: None,
        family: None,
        brief_bytes: 0,
        stable_bytes: 0,
        stable_hash: "0".repeat(16),
        lessons_applied: vec![],
        lessons_left_out: vec![],
        resumes: None,
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let role = role_token(&world, "coordinator");
    let post = |token: &str, reply_to: Option<&str>| {
        let mut args = vec!["post", "--from", "coordinator", "--text", "status"];
        match reply_to {
            Some(root) => args.extend(["--kind", "reply", "--reply-to", root]),
            None => args.extend(["--kind", "note", "--to", "surveyor"]),
        }
        match ask_as(&world, &args, role_uid(), Some(token)) {
            Response::Ok(output) => output.text,
            refused => panic!("{refused:?}"),
        }
    };
    let stamped = post("yard_activation_1", None);
    post("yard_activation_1", Some(&stamped));
    post(&role, None);

    let output = world.ask(&["activation", "cost", "--role", "coordinator", "--days", "1"]);
    assert_eq!(output.value[0]["unprompted_notes"], 1, "{}", output.value);
    assert!(
        output.text.contains("unprompted notes 1"),
        "{}",
        output.text
    );
    let _ = std::fs::remove_file(&charter);
}

/// Roles ticket R13: `yard activation cost --quality` prints, for the day,
/// the rounds after the role's unpark with the rulings it counted, and the
/// decision posts replaced by another role, by itself and by the owner,
/// each with its ids; a bad `--day` is refused.
#[test]
fn activation_cost_quality_lists_each_figure_with_its_ids() {
    let world = World::new("quality");
    let id = world.ticket("ruled", TicketKind::Task);
    let store = &world.store;
    let event = |name: &str, payload: serde_json::Value| {
        store.append_event(id, name, &payload).unwrap();
    };
    event("parked", json!({ "reason": "surveyor" }));
    event("unparked", json!({ "by": "flywheel", "ruling": "D-1-1" }));
    (0..3).for_each(|_| event("fix.done", json!({})));
    event("merge.done", json!({}));
    let decide = |sender: &str, replaces: Option<i64>| {
        let new = yard::store::NewPost {
            sender: sender.to_string(),
            addressee: Some("surveyor".to_string()),
            kind: yard::store::PostKind::Decision,
            ticket: Some(id),
            reply_to: None,
            body: format!("{sender} rules."),
        };
        let reach = yard::store::NewReach {
            replaces,
            ..Default::default()
        };
        store.new_post_reaching(&new, Some(&reach)).unwrap().id
    };
    let [other, itself, owner] = [(); 3].map(|_| decide("flywheel", None));
    decide("surveyor", Some(other));
    decide("flywheel", Some(itself));
    decide("owner", Some(owner));
    let today = store.last_days(1).unwrap().remove(0);

    let output = world.ask(&[
        "activation",
        "cost",
        "--quality",
        "--role",
        "flywheel",
        "--day",
        &today,
    ]);
    let text = &output.text;
    assert!(text.starts_with(&format!("flywheel {today}\n")), "{text}");
    assert!(
        text.contains("review rounds after a ruling, median 2 of 1: D-1-1 (2)"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "replaced by another role or the owner within 7 days 2: P-{other} P-{owner}"
        )),
        "{text}"
    );
    assert!(
        text.contains(&format!("replaced by itself (corrections) 1: P-{itself}")),
        "{text}"
    );
    assert!(
        text.contains(&format!("replaced by the owner 1: P-{owner}")),
        "{text}"
    );
    assert!(text.contains("a D- ruling has no replace path"), "{text}");
    assert_eq!(output.value[0]["rounds_median"], 2.0);
    let error = refused(
        &world,
        &["activation", "cost", "--quality", "--day", "yesterday"],
    );
    assert!(error.contains("yesterday"), "{error}");
}

/// Harness ticket H9: `yard job wait` is for an activation, as `yard job
/// run` is: a role's own token, outside an activation, is refused.
#[test]
fn job_wait_is_refused_to_a_role_token_outside_an_activation() {
    let charter = hermetic::temp_path("wait-charter.md");
    std::fs::write(&charter, "# Coordinator\n\nCoordinate.\n").unwrap();
    let world = enforcing_with(
        "wait",
        &format!(
            "\n[roles.coordinator]\ncharter = {:?}\nmax_tokens_per_day = 1000000\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
            charter.display().to_string()
        ),
    );
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let opener = role_token(&world, "surveyor");
    let open = [
        "post", "--from", "surveyor", "--to", "owner", "--kind", "note", "--text", "look",
    ];
    let Response::Ok(root) = ask_as(&world, &open, role_uid(), Some(&opener)) else {
        panic!("the topic was not opened");
    };
    let subject = yard::store::Subject::parse(&format!("post:{}", root.text)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        stable_hash: "0".repeat(16),
        ..yard::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let coordinator = role_token(&world, "coordinator");
    let wait = ["job", "wait", "7"];
    let refused = refusal(ask_as(&world, &wait, role_uid(), Some(&coordinator)));
    assert!(refused.contains("activation's own token"), "{refused}");
    // With the activation's token it gets past that check.
    let other = match ask_as(&world, &wait, role_uid(), Some("yard_activation_1")) {
        Response::Error(error) => error,
        Response::Ok(output) => format!("{output:?}"),
    };
    assert!(!other.contains("activation's own token"), "{other}");
    let _ = std::fs::remove_file(&charter);
}

/// Roles ticket R14: a journal line is written only with an activation's
/// token and stamped from it; a role's token reads only its own lines, and
/// admin reads any.
#[test]
fn a_journal_line_needs_an_activation_token_and_a_role_reads_only_its_own() {
    let charter = hermetic::temp_path("journal-charter.md");
    std::fs::write(&charter, "# Coordinator\n\nCoordinate.\n").unwrap();
    let world = enforcing_with(
        "journal",
        &format!(
            "\n[roles.coordinator]\ncharter = {:?}\nmax_tokens_per_day = 1000000\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
            charter.display().to_string()
        ),
    );
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let opener = role_token(&world, "surveyor");
    let open = [
        "post", "--from", "surveyor", "--to", "owner", "--kind", "note", "--text", "look",
    ];
    let Response::Ok(root) = ask_as(&world, &open, role_uid(), Some(&opener)) else {
        panic!("the topic was not opened");
    };
    let subject = yard::store::Subject::parse(&format!("post:{}", root.text)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        stable_hash: "0".repeat(16),
        ..yard::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let coordinator = role_token(&world, "coordinator");
    let surveyor = role_token(&world, "surveyor");
    let add = ["journal", "add", "--text", "held: surveyor owes the scope"];
    let written = ask_as(&world, &add, role_uid(), Some("yard_activation_1"));
    let Response::Ok(written) = written else {
        panic!("{written:?}")
    };
    assert_eq!(written.text, "J-1");
    assert_eq!(written.value["activation"], id);
    assert_eq!(written.value["session_id"], format!("post:{}", root.text));
    assert!(
        refusal(ask_as(&world, &add, role_uid(), Some(&coordinator)))
            .contains("only from an activation")
    );
    let list = |token: &str, args: &[&str]| ask_as(&world, args, role_uid(), Some(token));
    match list(&coordinator, &["journal", "list"]) {
        Response::Ok(output) => assert_eq!(output.value.as_array().unwrap().len(), 1),
        refused => panic!("{refused:?}"),
    }
    match list(&surveyor, &["journal", "list"]) {
        Response::Ok(output) => assert_eq!(output.value, serde_json::json!([])),
        refused => panic!("{refused:?}"),
    }
    assert!(
        refusal(list(
            &surveyor,
            &["journal", "list", "--role", "coordinator"]
        ))
        .contains("only its own")
    );
    assert!(refusal(list(&surveyor, &["journal", "show", "J-1"])).contains("only its own"));
    let shown = world.ask(&["journal", "show", "J-1"]);
    assert!(shown.text.starts_with("J-1 coordinator"), "{}", shown.text);
    let _ = std::fs::remove_file(&charter);
}

/// Roles ticket R18: a role's token searches and queries the store through
/// yardd, and a lane's is refused both under every `enforce` value.
#[test]
fn a_role_searches_and_queries_the_store_and_a_lane_may_not() {
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("lookups-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let surveyor = role_token(&world, "surveyor");
        let lane = lane_token(&world, a);
        let note = [
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "note",
            "--text",
            "the flaky check again",
        ];
        let Response::Ok(_) = ask_as(&world, &note, role_uid(), Some(&surveyor)) else {
            panic!("{enforce}: the note was not posted");
        };
        let ask = |token: &str, args: &[&str]| ask_as(&world, args, role_uid(), Some(token));
        match ask(&surveyor, &["search", "flaky", "--kind", "post"]) {
            Response::Ok(output) => {
                assert_eq!(output.value.as_array().unwrap().len(), 1, "{enforce}");
                assert!(output.text.contains("[flaky]"), "{}", output.text);
            }
            refused => panic!("{enforce}: {refused:?}"),
        }
        match ask(&surveyor, &["query", "SELECT count(*) AS n FROM posts"]) {
            Response::Ok(output) => assert_eq!(output.value["rows"], json!([[1]]), "{enforce}"),
            refused => panic!("{enforce}: {refused:?}"),
        }
        match ask(&surveyor, &["query", "--schema"]) {
            Response::Ok(output) => assert!(output.text.contains("journal_own: id, role")),
            refused => panic!("{enforce}: {refused:?}"),
        }
        let why = refusal(ask(&surveyor, &["query", "SELECT * FROM tokens"]));
        assert!(why.contains("identity table"), "{enforce}: {why}");
        let why = refusal(ask(&surveyor, &["query", "SELECT * FROM journal"]));
        assert!(why.contains("journal_own"), "{enforce}: {why}");
        for args in [
            &["search", "flaky"][..],
            &["query", "SELECT 1"][..],
            &["query", "--schema"][..],
        ] {
            let why = refusal(ask(&lane, args));
            assert!(why.contains("search or query"), "{enforce} {args:?}: {why}");
        }
    }
}

/// Roles ticket R8: under identities enforcement an `improve` activation's
/// token runs only the run's writes. `unpark` is refused, a topic to
/// `owner` is opened and a topic to another role is refused; each refusal
/// is a `refusals` row; a ticket it files records the activation and shows
/// the label `improve` in `yard ticket list`.
#[test]
fn an_improve_token_runs_only_the_runs_writes_and_its_refusals_are_recorded() {
    let charter = hermetic::temp_path("improve-charter.md");
    std::fs::write(&charter, "# Coordinator\n\nCoordinate.\n").unwrap();
    let world = enforcing_with(
        "improve-scope",
        &format!(
            "\n[roles.coordinator]\ncharter = {:?}\nmax_tokens_per_day = 1000000\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
            charter.display().to_string()
        ),
    );
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let subject = yard::store::Subject::parse("improve").unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    let started = yard::store::Started {
        key: "act-1".to_string(),
        stable_hash: "0".repeat(16),
        ..yard::store::Started::default()
    };
    store.mark_running(id, &started).unwrap();
    let hash = yard::service::actor::hash("yard_activation_1");
    store
        .issue_activation_token(id, "coordinator", &hash, Timestamp(i64::MAX))
        .unwrap();
    let parked = world.ticket("parked", TicketKind::Task);
    let ask = |args: &[&str]| ask_as(&world, args, role_uid(), Some("yard_activation_1"));
    let topic = |to: &str| {
        let text = "t-1 should have been a repo decision";
        ask(&[
            "post",
            "--from",
            "coordinator",
            "--to",
            to,
            "--kind",
            "note",
            "--text",
            text,
        ])
    };

    let error = refusal(ask(&["unpark", &parked.to_string(), "--by", "coordinator"]));
    assert!(error.contains("improve activation may not"), "{error}");
    let opened = topic("owner");
    assert!(matches!(opened, Response::Ok(_)), "{opened:?}");
    let error = refusal(topic("surveyor"));
    assert!(error.contains("improve activation posts only"), "{error}");
    // Its own journal (roles.md, section 10): a line, the list and a show.
    let added = ask(&["journal", "add", "--text", "held: owner owes the scope"]);
    assert!(matches!(added, Response::Ok(_)), "{added:?}");
    match ask(&["journal", "list"]) {
        Response::Ok(output) => assert_eq!(output.value.as_array().unwrap().len(), 1),
        refused => panic!("{refused:?}"),
    }
    let shown = ask(&["journal", "show", "J-1"]);
    assert!(matches!(shown, Response::Ok(_)), "{shown:?}");

    let period = store.improve_period("coordinator").unwrap();
    let groups = store.improve_refusals("coordinator", &period).unwrap();
    assert_eq!(groups.len(), 2, "{groups:?}");
    assert!(
        groups.iter().any(|group| group.contains("(R-1; unpark)")),
        "{groups:?}"
    );
    assert!(
        groups.iter().any(|group| group.contains("; post)")),
        "{groups:?}"
    );
    assert!(
        groups
            .iter()
            .all(|group| group.contains(&format!("A-{id}"))),
        "{groups:?}"
    );

    let filed = ask(&[
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "A defect",
    ]);
    assert!(matches!(filed, Response::Ok(_)), "{filed:?}");
    let ticket = world
        .store
        .list_tickets()
        .unwrap()
        .into_iter()
        .find(|ticket| ticket.title == "A defect")
        .unwrap();
    assert_eq!(ticket.activation, Some(id));
    assert_eq!(ticket.labels, vec!["improve".to_string()]);
    let listed = world.ask(&["ticket", "list"]);
    assert!(
        listed.text.contains("A defect\tlabels: improve"),
        "{}",
        listed.text
    );
    let _ = std::fs::remove_file(&charter);
}

/// A lane token minted under `holder`'s claim on `ticket`, as the conductor
/// mints one at a job's start.
fn claimed_lane_token(world: &World, ticket: TicketId, holder: &str, token: &str) -> String {
    let hash = yard::service::actor::hash(token);
    world.store.issue_lane_token(ticket, holder, &hash).unwrap();
    token.to_string()
}

/// D-159-1: `yard lane stop` keeps the claim and revokes the lane's tokens
/// at once, whatever the lease says; the lane the conductor starts after the
/// unpark gets a fresh token from its launch, and that one writes.
#[test]
fn a_stopped_lanes_token_is_refused_before_its_lease_ends_and_the_next_lane_gets_a_new_one() {
    let mut world = enforcing_with("on-stop-token", "\n[roles.coordinator]\n");
    let role = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    // The lane runs its jobs, then waits on CI with its claim.
    world.pending_ci();
    assert_eq!(world.tick(), [a]);
    let launched = world.lanes.jobs.lock().unwrap().started();
    let old = launched.last().unwrap().token.clone().unwrap().0;
    let new = ["ticket", "new", "--repo", "example/widgets", "--title", "T"];
    let write = |world: &World, token: &str| ask_as(world, &new, own() + 3, Some(token));
    let as_role = |world: &World, args: &[&str]| ask_as(world, args, role_uid(), Some(&role));
    assert!(matches!(write(&world, &old), Response::Ok(_)));

    let stopped = as_role(&world, &["lane", "stop", "t-1", "--why", "misbehaving"]);
    assert!(matches!(stopped, Response::Ok(_)), "{stopped:?}");
    assert!(world.store.is_claimed(a).unwrap());
    for spec in &launched {
        let token = &spec.token.as_ref().unwrap().0;
        assert_eq!(refusal(write(&world, token)), "unauthorized");
    }

    let unparked = as_role(&world, &["unpark", "t-1", "--note", "try again"]);
    assert!(matches!(unparked, Response::Ok(_)), "{unparked:?}");
    let before = launched.len();
    {
        // CI fails and main now conflicts, so the resumed lane starts a job
        // to repair the merge.
        let git = world.lanes.git.lock().unwrap();
        let head = git.pushed().last().cloned().unwrap();
        git.set_merge_main(yard::ports::git::MergeMain::Conflict {
            main: yard::types::CommitSha("main1".to_string()),
            paths: vec!["src/widget.rs".to_string()],
        });
        let failed = FakeGitHub::snapshot(&head, CheckState::Failed);
        let github = world.lanes.github.lock().unwrap();
        github.set_pr(yard::types::PrNumber(1), failed).unwrap();
    }
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&a));
    // The job the conductor started after the unpark got a token of its own.
    let after = world.lanes.jobs.lock().unwrap().started();
    let fresh = after[before..].iter().rfind(|spec| spec.ticket == a);
    let fresh = fresh.expect("no job of the lane after the unpark");
    let fresh = fresh.token.clone().expect("no token after the unpark").0;
    assert_ne!(fresh, old);
    assert!(matches!(write(&world, &fresh), Response::Ok(_)));
    assert_eq!(refusal(write(&world, &old)), "unauthorized");
}

/// `yard job end` takes the key of the job the caller's token was minted for
/// and no other: a token kept from an earlier job ends no later one.
#[test]
fn a_lane_token_ends_only_the_job_it_was_minted_for() {
    let world = enforcing("job-end-token", "on");
    let a = world.ticket("a", TicketKind::Task);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let first = world
        .store
        .new_job(run, a, yard::ports::job_runner::JobKind::Build)
        .unwrap();
    let later = world
        .store
        .new_job(run, a, yard::ports::job_runner::JobKind::Build)
        .unwrap();
    let mint = |token: &str, key: &str| {
        let hash = yard::service::actor::hash(token);
        world.store.issue_job_token(a, holder, &hash, key).unwrap();
        token.to_string()
    };
    let old = mint("yard_lane_first", &first.key);
    let own_token = mint("yard_lane_later", &later.key);
    let form = r#"{"changed": "- A change.", "check": "- `cargo test`: passes",
                   "left_out": "", "weakened": "none"}"#;
    let end = |token: &str, job: &str| {
        let args = ["job", "end", "done", "--form", "-", "--job", job];
        let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(&args)).unwrap();
        let request = Request {
            command: cli.command,
            stdin: form.to_string(),
            token: Some(token.to_string()),
        };
        world.server().answer_from(&request, own() + 3)
    };

    // The first job's token, with the later job's key: refused, nothing
    // recorded, so the later job can still end itself.
    let error = refusal(end(&old, &later.key));
    assert!(error.contains("a job ends only itself"), "{error}");
    assert_eq!(world.store.handoff(later.id).unwrap(), None);
    let recorded = end(&own_token, &later.key);
    assert!(matches!(recorded, Response::Ok(_)), "{recorded:?}");
    assert!(world.store.handoff(later.id).unwrap().is_some());
}

/// D-159-1 under the migration modes: a revoked lane token is refused as
/// `unauthorized` under `off` and `warn` too, not run as an unknown caller.
#[test]
fn a_stopped_lanes_token_is_refused_under_off_and_warn() {
    for mode in ["off", "warn"] {
        let world = enforcing(&format!("{mode}-stop-token"), mode);
        let a = world.ticket("a", TicketKind::Task);
        let holder = "run@lane-host";
        world
            .store
            .claim(a, holder, Duration::from_secs(3600))
            .unwrap();
        let lane = claimed_lane_token(&world, a, holder, "yard_lane_stopmode");
        let new = ["ticket", "new", "--repo", "example/widgets", "--title", "T"];
        let write = || ask_as(&world, &new, own() + 3, Some(&lane));
        assert!(matches!(write(), Response::Ok(_)), "{mode}");

        let stopped = ask_as(
            &world,
            &["lane", "stop", "t-1", "--why", "misbehaving"],
            own(),
            None,
        );
        assert!(matches!(stopped, Response::Ok(_)), "{mode}: {stopped:?}");
        assert!(world.store.is_claimed(a).unwrap());
        assert_eq!(refusal(write()), "unauthorized", "{mode}");
    }
}

/// `yard ticket close` drops the claim, and the lane's token with it; `yard
/// token list` shows a live lane token with its ticket.
#[test]
fn a_lane_token_is_listed_with_its_ticket_and_dies_at_ticket_close() {
    let world = enforcing_with("on-close-token", "\n[roles.coordinator]\n");
    let role = role_token(&world, "coordinator");
    let a = world.ticket("a", TicketKind::Task);
    let holder = "run@lane-host";
    world
        .store
        .claim(a, holder, Duration::from_secs(3600))
        .unwrap();
    let lane = claimed_lane_token(&world, a, holder, "yard_lane_close");
    let new = ["ticket", "new", "--repo", "example/widgets", "--title", "T"];
    assert!(matches!(
        ask_as(&world, &new, own() + 3, Some(&lane)),
        Response::Ok(_)
    ));

    let Response::Ok(list) = ask_as(&world, &["token", "list"], own(), None) else {
        panic!("token list refused admin");
    };
    let line = list
        .text
        .lines()
        .find(|line| line.contains("lane:t-1"))
        .unwrap_or_else(|| panic!("{}", list.text));
    assert_eq!(line.split('\t').nth(2), Some("t-1"), "{line}");
    assert!(!list.text.contains("yard_lane_close"));

    let closed = ask_as(
        &world,
        &["ticket", "close", "t-1", "--note", "not wanted"],
        role_uid(),
        Some(&role),
    );
    assert!(matches!(closed, Response::Ok(_)), "{closed:?}");
    assert_eq!(
        refusal(ask_as(&world, &new, own() + 3, Some(&lane))),
        "unauthorized"
    );
    let Response::Ok(list) = ask_as(&world, &["token", "list"], own(), None) else {
        panic!("token list refused admin");
    };
    assert!(!list.text.contains("lane:t-1"), "{}", list.text);
}

/// A ticket of `repo` in `world`.
fn ticket_of(world: &World, repo: &str, title: &str) -> TicketId {
    let new = NewTicket {
        github_issue: None,
        repo: repo.to_string(),
        title: title.to_string(),
        body: String::new(),
        kind: TicketKind::Task,
        internal: false,
        blocked_by: Vec::new(),
        tier: Tier::Normal,
    };
    world.store.new_ticket(&new).unwrap().id
}

/// repos.md section 5: a large repo at its ceiling on a host leaves the
/// host's other lane to a small repo sharing it.
#[test]
fn a_repo_at_its_ceiling_leaves_a_host_lane_for_another_repo() {
    let mut world = World::with("repo-ceiling", |text| {
        text.replacen(
            "merge_uncounted = [\"Cargo.lock\"]\n",
            "merge_uncounted = [\"Cargo.lock\"]\nlanes = 1\n",
            1,
        )
        .replacen(
            "\n[hosts.lane-host]\n",
            "\n[repos.\"example/gadgets\"]\nbase_branch = \"main\"\ncheck = \"true\"\n\n[hosts.lane-host]\n",
            1,
        )
    });
    world.pending_ci();
    assert_eq!(world.config().repos["example/widgets"].lanes, Some(1));
    let [w1, w2] = ["w1", "w2"].map(|title| world.ticket(title, TicketKind::Task));
    let small = ticket_of(&world, "example/gadgets", "small");
    // The host has two lanes; the large repo takes one, the small the other.
    assert_eq!(world.tick(), [w1, small]);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, w2), None);
}

/// repos.md section 5, D-180-1: a host whose disk is under its floor is
/// offered no ticket, one `host:<name>:disk` alert goes to switchyard, and
/// placement resumes when space returns.
#[test]
fn a_host_below_its_disk_floor_gets_no_placement_and_one_alert_until_space_returns() {
    use yard::gauges::{DiskGauge, Gauges, Memory};
    use yard::store::{PostFilter, PostKind};

    let mut world = World::new("disk-floor");
    let reading = |free_gb| Gauges {
        disks: vec![DiskGauge {
            path: "/w".to_string(),
            free_gb,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        memory: Some(Memory {
            total_mb: 30_000,
            avail_mb: 10_000,
        }),
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    };
    let slots = world.shared.slots("lane-host");
    slots.set_gauges(Some(reading(5)));
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, a), None);
    let status = world.ask(&["status"]);
    let conditions = status.value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:lane-host:disk");
    assert_eq!(conditions[0]["role"], "switchyard");
    assert!(
        status.text.contains("past its disk floor"),
        "{}",
        status.text
    );

    let posts = |world: &World, kind| {
        world
            .store
            .read_posts(&PostFilter {
                addressee: "switchyard",
                after: 0,
                kind: Some(kind),
                open_questions: false,
            })
            .unwrap()
            .into_iter()
            .filter(|post| post.sender == "yardd")
            .map(|post| post.body)
            .collect::<Vec<_>>()
    };
    world.clock.advance(Duration::from_secs(31 * 60));
    world.tick();
    world.tick();
    let alerts = posts(&world, PostKind::Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert!(alerts[0].starts_with("Wait host:"), "{alerts:?}");
    assert_eq!(placed_on(&world, a), None);

    slots.set_gauges(Some(reading(40)));
    assert_eq!(world.tick(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    let notes = posts(&world, PostKind::Closed);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(world.ask(&["status"]).value["conditions"], json!([]));
}

/// D-180-1: a host past a limit that nothing waits on opens no record.
#[test]
fn a_host_past_its_floor_with_no_work_waiting_opens_no_condition() {
    use yard::gauges::{Gauges, Memory};

    let mut world = World::new("memory-floor-idle");
    world.shared.slots("lane-host").set_gauges(Some(Gauges {
        disks: Vec::new(),
        memory: Some(Memory {
            total_mb: 30_000,
            avail_mb: 1_000,
        }),
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    }));
    world.tick();
    let status = world.ask(&["status"]).value;
    assert_eq!(status["conditions"], json!([]));
    assert_eq!(status["hosts"][0]["guards"]["past"], json!(["memory"]));
}

/// `World::with`'s edit: the large repo's ceiling is one lane on a host of two.
fn ceiling_of_one(text: String) -> String {
    text.replacen(
        "merge_uncounted = [\"Cargo.lock\"]\n",
        "merge_uncounted = [\"Cargo.lock\"]\nlanes = 1\n",
        1,
    )
}

/// repos.md section 5, order.md section 4: the fix for a red main passes the
/// host's cap, never its repo's ceiling, so the host's other lane stays for
/// another repo.
#[test]
fn a_marked_fix_does_not_pass_its_repos_lane_ceiling() {
    let mut world = World::with("fix-repo-ceiling", ceiling_of_one);
    world.pending_ci();
    let first = world.ticket("first", TicketKind::Task);
    assert_eq!(world.tick(), [first]);
    world.lanes.green.store(false, Ordering::SeqCst);
    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "test x fails on main");
    world.clock.advance(WAIT);
    let launched = world.tick();
    assert!(!launched.contains(&fix), "{launched:?}");
    assert_eq!(placed_on(&world, fix), None);
}

/// A placed ticket whose claim expired is held by a host below its disk
/// floor, and the condition counts it (D-180-1).
#[test]
fn a_placed_ticket_held_by_a_host_below_its_floor_is_one_of_the_conditions_tickets() {
    use yard::gauges::{DiskGauge, Gauges};

    let mut world = World::new("placed-guard");
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .append_event(a, "placed", &json!({"host": "lane-host"}))
        .unwrap();
    world.shared.slots("lane-host").set_gauges(Some(Gauges {
        disks: vec![DiskGauge {
            path: "/w".to_string(),
            free_gb: 5,
            min_free_gb: 20,
            lanes: true,
            unreadable: false,
        }],
        memory: None,
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    }));
    assert_eq!(world.tick(), []);
    let status = world.ask(&["status"]);
    let conditions = status.value["conditions"].as_array().unwrap();
    assert_eq!(conditions.len(), 1, "{conditions:?}");
    assert_eq!(conditions[0]["name"], "host:lane-host:disk");
    assert_eq!(conditions[0]["tickets"], json!([a.to_string()]));
}

/// A worker host that registered and has sent no reading is offered no
/// ticket until its first one arrives, whatever the reading then shows.
#[test]
fn a_worker_host_with_no_reading_yet_takes_no_ticket_until_one_arrives() {
    use yard::gauges::{Gauges, Memory};

    let mut world = two_hosts("no-reading", |text| text);
    let _far = fake_worker(&world.shared, "far-host", &["example/widgets"]);
    world.shared.slots("far-host").await_gauges();
    let a = world.ticket("a", TicketKind::Task);
    // `lane-host` has its single lane free, so `a` goes there; fill it first.
    let b = world.ticket("b", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert_eq!(placed_on(&world, a).as_deref(), Some("lane-host"));
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, b), None);
    world.shared.slots("far-host").set_gauges(Some(Gauges {
        disks: Vec::new(),
        memory: Some(Memory {
            total_mb: 30_000,
            avail_mb: 20_000,
        }),
        mem_pressure: None,
        min_avail_mem_pct: 10,
        max_mem_pressure: None,
        ..Default::default()
    }));
    assert_eq!(world.tick(), [b]);
    assert_eq!(placed_on(&world, b).as_deref(), Some("far-host"));
}

/// repos.md section 5: after a restart a build still running keeps its
/// repo, so its repo's ceiling on builds counts it.
#[test]
fn a_build_found_after_a_restart_counts_against_its_repos_build_ceiling() {
    use yard::service::gate::Need;

    let world = World::with("recover-ceiling", |text| {
        text.replacen(
            "merge_uncounted = [\"Cargo.lock\"]\n",
            "merge_uncounted = [\"Cargo.lock\"]\nbuilds = 1\n",
            1,
        )
    });
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    world.running_check(a);
    // A restarted yardd: new slots, the runner still has the check.
    let shared = Shared::new(2);
    let jobs = world.lanes.jobs.lock().unwrap();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    let slots = shared.slots("lane-host");
    assert_eq!(slots.in_use(), 1);
    let need = Need::of(world.config(), "example/widgets", a);
    assert_eq!(need.builds, Some(1));
    let held = slots.take("second", Duration::ZERO, &need);
    assert!(
        matches!(held, Err(yard::service::gate::HeldBack::RepoFull { .. })),
        "{held:?}"
    );
}

/// A world whose one host runs its jobs through a worker, under `enforce`.
fn worker_world(name: &str, enforce: &str) -> World {
    World::with(name, |text| {
        text.replace(
            "[hosts.lane-host]\n",
            "[hosts.lane-host]\nworker_token = \"keys/lane-host.token\"\n",
        )
        .replace(
            "host = \"lane-host\"\n",
            "host = \"lane-host\"\nworker_listen = \"127.0.0.1:7879\"\n",
        )
        .replace("enforce = \"off\"", &format!("enforce = \"{enforce}\""))
    })
}

/// What the service answers `args` with, refused or not.
fn answer(world: &World, args: &[&str]) -> Result<Output, String> {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: String::new(),
        token: None,
    };
    match world.server().answer(&request) {
        Response::Ok(output) => Ok(output),
        Response::Error(error) => Err(error),
    }
}

/// Identities 6: `yard review trust-on` is refused while yardd runs jobs
/// as its own children, while `enforce` is not `on`, and while the store
/// holds a record by `worker:review`; each refusal writes nothing.
#[test]
fn review_trust_on_is_refused_until_nothing_can_pass_as_the_review_worker() {
    let trust_on = ["review", "trust-on"];
    let in_process = World::new("trust-in-process");
    let refused = answer(&in_process, &trust_on).unwrap_err();
    assert!(refused.contains("own children"), "{refused}");
    assert!(!in_process.store.review_trusted().unwrap());

    let warn = worker_world("trust-warn", "warn");
    let refused = answer(&warn, &trust_on).unwrap_err();
    assert!(refused.contains("enforce"), "{refused}");
    assert!(!warn.store.review_trusted().unwrap());

    let traced = worker_world("trust-traced", "on");
    let ticket = traced.ticket("Reviewed as admin", TicketKind::Task);
    let payload = serde_json::json!({
        "job": 1, "review": 1, "commit": "c1", "findings": [], "by": "worker:review"
    });
    traced
        .store
        .append_event(ticket, "review.done", &payload)
        .unwrap();
    let refused = answer(&traced, &trust_on).unwrap_err();
    assert!(refused.contains("worker:review"), "{refused}");
    assert!(!traced.store.review_trusted().unwrap());

    // The amendment of 2026-12-06: refused while a configured repo allows
    // auto-merge, as GitHub answers, which would merge on a `yard/review`
    // posted before trust-on; once it is turned off, trust-on goes through.
    let clean = worker_world("trust-clean", "on");
    let github = || clean.lanes.github.lock().unwrap();
    github().set_allows_auto_merge("example/widgets", true);
    let refused = answer(&clean, &trust_on).unwrap_err();
    assert!(
        refused.contains("example/widgets allows auto-merge"),
        "{refused}"
    );
    assert!(!clean.store.review_trusted().unwrap());
    assert_eq!(clean.store.review_epoch().unwrap(), 0);
    github().set_allows_auto_merge("example/widgets", false);
    answer(&clean, &trust_on).unwrap();
    assert_eq!(clean.store.review_epoch().unwrap(), 1);
    assert!(clean.store.review_trusted().unwrap());
    let again = answer(&clean, &trust_on).unwrap_err();
    assert!(again.contains("on already"), "{again}");
}

/// D-63-1, item 3: with trust on, a restart recovers a review that ran on
/// the lane host before `trust-on` as it recovers any job there, and leaves
/// alone one sent to the review worker, which its worker holds.
#[test]
fn a_restart_after_trust_on_recovers_a_lane_hosts_review_and_leaves_the_review_workers() {
    let world = World::new("recover-review-trust");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let before = world.store.new_job(run, a, JobKind::Review).unwrap();
    world.store.trust_reviews("admin").unwrap();
    let sent = world.store.new_job(run, a, JobKind::Review).unwrap();
    world
        .store
        .order_review(&sent.key, &yard::types::CommitSha("c1".to_string()))
        .unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &world.shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    let left: Vec<_> = world
        .store
        .unfinished_jobs(a)
        .unwrap()
        .into_iter()
        .map(|job| job.key)
        .collect();
    assert_eq!(left, std::slice::from_ref(&sent.key));
    assert!(!left.contains(&before.key));
}

/// Send `args` with `stdin` as a role, from the role's uid.
fn ask_role(world: &World, token: &str, args: &[&str], stdin: &str) -> Response {
    let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
    let request = Request {
        command: cli.command,
        stdin: stdin.to_string(),
        token: Some(token.to_string()),
    };
    world.server().answer_from(&request, role_uid())
}

fn answered(response: Response) -> Output {
    match response {
        Response::Ok(output) => output,
        Response::Error(error) => panic!("{error}"),
    }
}

/// Upload `bytes` as `name` the way `yard post --file` does: begin, chunks
/// of at most 512 KiB, end with the hash (D-318-1 part 1).
fn upload_as(world: &World, token: &str, name: &str, bytes: &[u8]) -> i64 {
    use base64::Engine as _;
    let size = bytes.len().to_string();
    let begun = answered(ask_role(
        world,
        token,
        &["file", "begin", "--name", name, "--size", &size],
        "",
    ));
    let upload = begun.value["upload"].as_i64().unwrap().to_string();
    let mut offset = 0;
    for chunk in bytes.chunks(yard::store::CHUNK_MAX_BYTES) {
        let at = offset.to_string();
        let text = base64::engine::general_purpose::STANDARD.encode(chunk);
        answered(ask_role(
            world,
            token,
            &["file", "chunk", &upload, "--offset", &at],
            &text,
        ));
        offset += chunk.len();
    }
    let hash = yard::service::owner::sha256_hex(bytes);
    let ended = answered(ask_role(
        world,
        token,
        &["file", "end", &upload, "--hash", &hash],
        "",
    ));
    ended.value["id"].as_i64().unwrap()
}

/// A world whose database disk has no floor, so an upload does not depend
/// on the free space of the machine running the tests.
fn files_world(name: &str) -> World {
    enforcing_with(
        name,
        "\n[[hosts.lane-host.disks]]\npath = \"/\"\nmin_free_gb = 0\n",
    )
}

/// Console 43: a role's files go up in chunks on the socket, a post takes
/// them by id, and `yard read` and `yard file get` give them back. A role
/// may not read another's waiting upload, remove another's file, or purge.
#[test]
fn a_role_posts_reads_and_removes_its_files_on_the_socket() {
    let world = files_world("files-role");
    let surveyor = role_token(&world, "surveyor");
    let flywheel = role_token(&world, "flywheel");

    // Over one chunk, to see the parts join.
    let big: Vec<u8> = b"# notes\n".repeat(80_000);
    let notes = upload_as(&world, &surveyor, "notes.md", &big);
    let id = notes.to_string();
    let post = answered(ask_role(
        &world,
        &surveyor,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "note",
            "--text",
            "see",
            "--file-id",
            &id,
        ],
        "",
    ));
    let post = post.value["id"].as_i64().unwrap().to_string();
    let read = answered(ask_role(&world, &flywheel, &["read", "--id", &post], ""));
    assert_eq!(read.value["files"][0]["id"], json!(notes));
    assert_eq!(read.value["files"][0]["kind"], json!("markdown"));
    assert!(
        read.notes
            .iter()
            .any(|line| line.starts_with(&format!("file\t{id}\tmarkdown\t"))),
        "{:?}",
        read.notes
    );

    // Another role reads it back in parts.
    let mut got = Vec::new();
    loop {
        use base64::Engine as _;
        let at = got.len().to_string();
        let part = answered(ask_role(
            &world,
            &flywheel,
            &["file", "read", &id, "--offset", &at, "--length", "524288"],
            "",
        ));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(part.value["bytes"].as_str().unwrap())
            .unwrap();
        if bytes.is_empty() {
            break;
        }
        got.extend(bytes);
    }
    assert_eq!(got, big);

    // `yard file get` names a local path: the client writes it, yardd never.
    let out = refusal(ask_role(
        &world,
        &flywheel,
        &["file", "get", &id, "--out", "/tmp/x"],
        "",
    ));
    assert!(out.contains("out"), "{out}");
    let path = refusal(ask_role(
        &world,
        &surveyor,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "note",
            "--text",
            "x",
            "--file",
            "/etc/hosts",
        ],
        "",
    ));
    assert!(path.contains("file"), "{path}");

    // Another's waiting upload is not readable; another's file not removable.
    let waiting = upload_as(&world, &flywheel, "w.txt", b"waiting").to_string();
    let error = refusal(ask_role(
        &world,
        &surveyor,
        &["file", "read", &waiting, "--offset", "0", "--length", "10"],
        "",
    ));
    assert!(error.contains("no file"), "{error}");
    let error = refusal(ask_role(&world, &flywheel, &["file", "rm", &id], ""));
    assert!(error.contains("remove"), "{error}");
    let error = refusal(ask_role(&world, &flywheel, &["file", "purge"], ""));
    assert!(error.contains("purge"), "{error}");

    // Its sender removes it: the read still lists it, marked removed, and it
    // is no longer served.
    answered(ask_role(&world, &surveyor, &["file", "rm", &id], ""));
    let read = answered(ask_role(&world, &flywheel, &["read", "--id", &post], ""));
    assert_eq!(read.value["files"][0]["id"], json!(notes));
    assert_eq!(read.value["files"][0]["removed"], json!(true));
    assert!(
        read.notes
            .iter()
            .any(|line| line.starts_with(&format!("file\t{id}\tmarkdown\t"))
                && line.ends_with("\tremoved")),
        "{:?}",
        read.notes
    );
    let error = refusal(ask_role(
        &world,
        &flywheel,
        &["file", "read", &id, "--offset", "0", "--length", "10"],
        "",
    ));
    assert!(error.contains("no file"), "{error}");

    // A post with no file carries an empty `files`.
    let bare = answered(ask_role(
        &world,
        &surveyor,
        &[
            "post", "--from", "surveyor", "--to", "owner", "--kind", "note", "--text", "bare",
        ],
        "",
    ));
    let bare = bare.value["id"].as_i64().unwrap().to_string();
    let read = answered(ask_role(&world, &flywheel, &["read", "--id", &bare], ""));
    assert_eq!(read.value["files"], json!([]), "{}", read.value);
}

/// An eleventh file, an unknown id or a used one refuses the whole post.
#[test]
fn a_post_with_an_eleventh_unknown_or_used_file_is_refused_whole() {
    let world = files_world("files-refused");
    let surveyor = role_token(&world, "surveyor");
    let ids: Vec<String> = (0..11)
        .map(|n| {
            upload_as(
                &world,
                &surveyor,
                &format!("{n}.txt"),
                format!("{n}").as_bytes(),
            )
            .to_string()
        })
        .collect();
    let post = |ids: &[String]| {
        let mut args = vec![
            "post", "--from", "surveyor", "--to", "owner", "--kind", "note", "--text", "x",
        ];
        for id in ids {
            args.extend(["--file-id", id.as_str()]);
        }
        ask_role(&world, &surveyor, &args, "")
    };
    let eleven = refusal(post(&ids));
    assert!(eleven.contains("at most 10"), "{eleven}");
    refusal(post(&["999".to_string()]));
    answered(post(&ids[..1]));
    let used = refusal(post(&ids[..1]));
    assert!(used.contains(&ids[0]), "{used}");
    let posts = world
        .store
        .read_posts(&yard::store::PostFilter {
            addressee: "owner",
            after: 0,
            kind: None,
            open_questions: false,
        })
        .unwrap();
    assert_eq!(posts.len(), 1, "{posts:?}");
}

/// A lane-host with `lanes` lanes, as many build slots, and `jobs` set in
/// its config when given.
fn job_world(name: &str, lanes: u32, jobs: Option<u32>) -> World {
    World::with(name, |text| {
        let text = text
            .replacen("lanes = 2\n", &format!("lanes = {lanes}\n"), 1)
            .replacen("builds = 1\n", &format!("builds = {lanes}\n"), 1);
        match jobs {
            Some(jobs) => text.replacen("# jobs = 2\n", &format!("jobs = {jobs}\n"), 1),
            None => text,
        }
    })
}

impl World {
    /// `tickets` claimed by this host, each with a build running that no
    /// pass waits on, counted as running so no pass starts over them: the
    /// jobs hold their job slots as a restart finds them.
    fn running_jobs(&self, tickets: &[TicketId]) -> Vec<String> {
        let mut keys = Vec::new();
        for ticket in tickets {
            self.store
                .claim(*ticket, "run@lane-host", Duration::from_secs(3600))
                .unwrap();
            keys.push(self.running_build(*ticket));
            self.shared.lock().running.insert(*ticket);
        }
        let jobs = self.lanes.jobs.lock().unwrap();
        yard::service::reserve_unfinished(
            &self.store,
            self.config(),
            "lane-host",
            &self.shared,
            &*jobs,
            None,
            Some(&[]),
        )
        .unwrap();
        keys
    }

    /// Whether any job of `ticket` was started.
    fn started_a_job(&self, ticket: TicketId) -> bool {
        let jobs = self.store.jobs(ticket).unwrap();
        jobs.iter().any(|job| job.handle.is_some())
    }
}

/// worker.md section 6a: with lanes 4 and jobs 2 on one host, four tickets
/// are claimed and two jobs run at once; a ticket waiting on CI holds a
/// lane and no job slot.
#[test]
fn with_lanes_4_and_jobs_2_four_tickets_are_claimed_and_two_jobs_run() {
    let mut world = job_world("job-cap", 4, Some(2));
    world.pending_ci();
    let tickets = ["a", "b", "c", "d"].map(|title| world.ticket(title, TicketKind::Task));
    let keys = world.running_jobs(&tickets[..2]);
    let slots = world.shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 2);

    // c and d take the two free lanes; their jobs wait for a job slot.
    assert_eq!(world.tick(), tickets[2..]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), tickets);
    assert_eq!(
        slots.job_tickets(),
        std::collections::BTreeSet::from([tickets[0], tickets[1]])
    );
    // Held: nothing started, no wait condition, no park, and each keeps
    // its lane.
    for held in &tickets[2..] {
        assert!(!world.started_a_job(*held));
        assert_ne!(world.last_event(*held), "parked");
    }
    let status = world.ask(&["status"]);
    assert_eq!(status.value["conditions"], json!([]));
    assert_eq!(status.value["parked"], json!([]));
    assert_eq!(status.value["job_slots"], json!({"in_use": 2, "cap": 2}));
    assert_eq!(
        status.value["lanes"],
        json!({"in_use": 4, "cap": 4, "waiting": 2})
    );
    assert!(
        status
            .text
            .contains("\nlanes: 4 of 4\nwaiting: 2\njobs: 2 of 2\n"),
        "{}",
        status.text
    );
    assert!(
        status
            .text
            .contains("; lanes 4 of 4; waiting 2; jobs 2 of 2;"),
        "{}",
        status.text
    );

    // The two jobs end and their passes go on; every ticket comes to wait
    // on CI, holding its lane and no job slot.
    world.shared.lock().running.clear();
    for key in &keys {
        slots.free_key(key);
    }
    for _ in 0..4 {
        world.clock.advance(WAIT);
        world.tick();
    }
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), tickets);
    for ticket in tickets {
        assert!(world.started_a_job(ticket), "{ticket}");
    }
    assert_eq!(slots.jobs_in_use(), 0);
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["lanes"],
        json!({"in_use": 4, "cap": 4, "waiting": 4})
    );
}

/// A config with no `jobs` behaves as before: the job cap is the lane cap,
/// so a ticket in each lane runs its job.
#[test]
fn a_config_with_no_jobs_caps_jobs_at_the_lane_cap() {
    let mut world = job_world("no-job-cap", 3, None);
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a, b]);

    assert_eq!(world.tick(), [c]);
    assert!(world.started_a_job(c));
    let status = world.ask(&["status"]);
    assert_eq!(status.value["job_slots"]["cap"], 3);
    let caps = world.ask(&["caps", "--host", "lane-host"]);
    assert_eq!(caps.text, "lane-host: lanes 3, builds 3, jobs 3");
}

/// `yard caps --jobs` lowers the job cap under the config's, and prints the
/// asked and in-effect caps; asked over the config, the config holds.
#[test]
fn yard_caps_sets_the_job_cap_under_the_hosts_ceiling() {
    let mut world = job_world("caps-jobs", 3, Some(2));
    world.pending_ci();
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a]);

    let lowered = world.ask(&["caps", "--host", "lane-host", "--jobs", "1"]);
    assert_eq!(lowered.text, "lane-host: lanes 3, builds 3, jobs 1");
    assert_eq!(lowered.value["asked"]["jobs"], 1);
    assert_eq!(lowered.value["effective"]["jobs"], 1);
    assert_eq!(world.tick(), [b]);
    assert!(!world.started_a_job(b));

    let raised = world.ask(&["caps", "--host", "lane-host", "--jobs", "5"]);
    assert_eq!(
        raised.text,
        "lane-host: lanes 3, builds 3, jobs 5; in effect lanes 3, builds 3, jobs 2: the host's ceiling"
    );
    assert_eq!(raised.value["effective"]["jobs"], 2);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b]);
    assert!(world.started_a_job(b));
}

/// `yard caps --jobs` on a host with no caps row stores the job cap and
/// nothing else: the host's lanes and builds stay its config's, so a config
/// raised later is not held down by a value the role never set.
#[test]
fn yard_caps_jobs_alone_stores_no_lane_or_build_cap() {
    let world = job_world("caps-jobs-only", 3, None);
    assert_eq!(world.store.caps("lane-host").unwrap(), None);
    world.ask(&["caps", "--host", "lane-host", "--jobs", "2"]);
    assert_eq!(world.store.job_cap("lane-host").unwrap(), Some(2));
    assert_eq!(world.store.caps("lane-host").unwrap(), None);
    // Setting the lanes stores them, and keeps the job cap.
    world.ask(&["caps", "--host", "lane-host", "--lanes", "2"]);
    assert_eq!(world.store.job_cap("lane-host").unwrap(), Some(2));
    assert_eq!(world.store.caps("lane-host").unwrap().unwrap().lanes, 2);
}

/// worker.md section 6a: the job cap falls back for each source not given.
#[test]
fn the_job_cap_falls_back_for_each_unset_source() {
    struct Row {
        what: &'static str,
        /// `jobs` in the host's config.
        config: Option<u32>,
        /// `yard caps --jobs`.
        asked: Option<u32>,
        /// The worker's `capacity` (lanes, jobs); `None` for the host in
        /// process.
        capacity: Option<(Option<u32>, Option<u32>)>,
        /// (asked, ceiling, cap in effect).
        want: (Option<u32>, Option<u32>, Option<u32>),
    }
    let rows = [
        Row {
            what: "in process, nothing set: the lane cap",
            config: None,
            asked: None,
            capacity: None,
            want: (Some(3), Some(3), Some(3)),
        },
        Row {
            what: "in process, config jobs",
            config: Some(2),
            asked: None,
            capacity: None,
            want: (Some(2), Some(2), Some(2)),
        },
        Row {
            what: "in process, a role over the config",
            config: Some(2),
            asked: Some(5),
            capacity: None,
            want: (Some(5), Some(2), Some(2)),
        },
        Row {
            what: "in process, a role under the lanes",
            config: None,
            asked: Some(1),
            capacity: None,
            want: (Some(1), Some(3), Some(1)),
        },
        Row {
            what: "worker, no capacity.jobs: capacity.lanes",
            config: None,
            asked: None,
            capacity: Some((Some(2), None)),
            want: (Some(2), Some(2), Some(2)),
        },
        Row {
            what: "worker, capacity.jobs",
            config: None,
            asked: None,
            capacity: Some((Some(2), Some(1))),
            want: (Some(2), Some(1), Some(1)),
        },
        Row {
            what: "worker, config jobs under capacity.jobs",
            config: Some(1),
            asked: None,
            capacity: Some((None, Some(2))),
            want: (Some(1), Some(2), Some(1)),
        },
        Row {
            what: "worker, a role over capacity.jobs",
            config: None,
            asked: Some(5),
            capacity: Some((None, Some(2))),
            want: (Some(5), Some(2), Some(2)),
        },
        Row {
            what: "worker, no ceiling at all: the lane cap",
            config: None,
            asked: None,
            capacity: Some((None, None)),
            want: (Some(3), None, Some(3)),
        },
    ];
    for (n, row) in rows.iter().enumerate() {
        let remote = row.capacity.is_some();
        let host = if remote { "far-host" } else { "lane-host" };
        let world = World::with(&format!("job-fallback-{n}"), |text| {
            let jobs = row
                .config
                .map(|jobs| format!("jobs = {jobs}\n"))
                .unwrap_or_default();
            let text = text.replacen("lanes = 2\n", "lanes = 3\n", 1);
            match remote {
                false => text.replacen("# jobs = 2\n", &jobs, 1),
                true => text
                    .replacen(
                        "\n[github]\n",
                        &format!("\n[hosts.far-host]\nlanes = 3\nbuilds = 1\n{jobs}worker_token = \"keys/far.token\"\n\n[github]\n"),
                        1,
                    )
                    .replacen("[service]\n", "[service]\nworker_listen = \"127.0.0.1:7979\"\n", 1),
            }
        });
        let _peer = row.capacity.map(|(lanes, jobs)| {
            fake_worker_jobs(
                &world.shared,
                host,
                &["example/widgets"],
                lanes,
                jobs,
                false,
            )
        });
        if let Some(asked) = row.asked {
            world.ask(&["caps", "--host", host, "--jobs", &asked.to_string()]);
        }
        let lanes = yard::dispatcher::caps(&world.store, world.config(), &world.shared, host)
            .unwrap()
            .lanes;
        let caps =
            yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, host, lanes)
                .unwrap();
        assert_eq!(
            (caps.asked, caps.ceiling, caps.cap),
            row.want,
            "{}",
            row.what
        );
    }

    // The review worker has no lanes: nothing fills in for its
    // `capacity.jobs`.
    let world = World::new("job-fallback-review");
    let review = "worker:review";
    let _peer = fake_worker_jobs(&world.shared, review, &[], None, None, false);
    let caps =
        yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, review, 0).unwrap();
    assert_eq!((caps.asked, caps.ceiling, caps.cap), (None, None, None));
    let status = world.ask(&["status"]);
    let hosts = status.value["hosts"].as_array().unwrap();
    let entry = hosts.iter().find(|host| host["name"] == review).unwrap();
    assert_eq!(entry["job_slots"], json!({"in_use": 0, "cap": null}));
    assert!(
        status
            .text
            .contains("\nhost worker:review: connected; jobs 0"),
        "{}",
        status.text
    );

    let world = World::new("job-fallback-review-cap");
    let _peer = fake_worker_jobs(&world.shared, review, &[], None, Some(2), false);
    let caps =
        yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, review, 0).unwrap();
    assert_eq!(
        (caps.asked, caps.ceiling, caps.cap),
        (None, Some(2), Some(2))
    );
    let status = world.ask(&["status"]);
    let hosts = status.value["hosts"].as_array().unwrap();
    let entry = hosts.iter().find(|host| host["name"] == review).unwrap();
    assert_eq!(entry["job_slots"], json!({"in_use": 0, "cap": 2}));
}

/// worker.md section 6c: `yard status` shows each host's `test_threads`
/// beside its ceilings: the config's for a host in `yardd`, the worker's own
/// as its `capacity` gave it for a remote one, and nothing until then.
#[test]
fn status_shows_each_hosts_test_threads() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("status-test-threads", |text| text);
    let far = |world: &World| {
        let status = world.ask(&["status"]);
        let hosts = status.value["hosts"].as_array().unwrap().clone();
        let entry = hosts.into_iter().find(|h| h["name"] == "far-host").unwrap();
        (entry["test_threads"].clone(), status.text)
    };
    let (shown, text) = far(&world);
    assert_eq!(shown, json!(null));
    assert!(text.contains("test_threads unknown"), "{text}");

    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: Some(2),
    });
    let (shown, text) = far(&world);
    assert_eq!(shown, json!(2));
    assert!(text.contains("test_threads 2"), "{text}");

    // A host in `yardd` shows the config's value, 4 by default.
    let status = world.ask(&["status"]).value;
    let here = status["hosts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "lane-host")
        .unwrap()
        .clone();
    assert_eq!(here["test_threads"], json!(4));
}

/// settings.md, "Worker files": `yard settings` prints, per host, the
/// worker's version and ceilings as it registered them and the host's
/// `test_threads`; a host in `yardd` gives yardd's own version and the
/// config's `test_threads`, and a worker not connected has neither version
/// nor ceilings.
#[test]
fn settings_prints_each_hosts_worker_version_ceilings_and_test_threads() {
    use yard::ports::job_runner::remote::Connection;
    use yard::worker::protocol::Message;
    let world = two_hosts("settings-hosts", |text| text);
    let host = |world: &World, name: &str| {
        let settings = world.ask(&["settings"]);
        let hosts = settings.value["hosts"].as_array().unwrap().clone();
        let entry = hosts.into_iter().find(|h| h["name"] == name).unwrap();
        (entry, settings.text)
    };
    let (far, text) = host(&world, "far-host");
    assert_eq!(far["connected"], json!(false));
    assert!(
        text.contains("host far-host: not connected; test_threads unknown"),
        "{text}"
    );

    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new("far-host", tcp.accept().unwrap().0));
    connection.set_version("9.8.7");
    assert!(world.shared.workers.insert(connection.clone()));
    connection.receive(Message::Capacity {
        lanes: Some(2),
        builds: Some(1),
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: Some(3),
    });
    let (far, text) = host(&world, "far-host");
    assert_eq!(far["version"], json!("9.8.7"));
    assert_eq!(
        far["ceilings"],
        json!({"lanes": 2, "builds": 1, "jobs": null})
    );
    assert_eq!(far["test_threads"], json!(3));
    assert!(
        text.contains(
            "host far-host: connected, worker version 9.8.7; ceilings lanes 2, builds 1, \
             jobs none; test_threads 3"
        ),
        "{text}"
    );

    let (here, text) = host(&world, "lane-host");
    assert_eq!(here["in_process"], json!(true));
    assert_eq!(here["test_threads"], json!(4));
    assert!(
        text.contains("host lane-host: runs in yardd, version "),
        "{text}"
    );
}

/// worker.md section 6a (D-340-2): `yardd` keeps the waiting set in memory,
/// so after a restart it is empty and a free job slot goes to the first
/// ticket to ask, though an urgent one that has not asked yet ranks above it.
#[test]
fn after_a_restart_the_first_ticket_to_ask_gets_the_free_job_slot() {
    let mut world = job_world("restart-order", 2, Some(1));
    world.pending_ci();
    let [older, urgent] = ["older", "urgent"].map(|title| world.ticket(title, TicketKind::Task));
    set_priority(&world, urgent, "urgent", Some("a user is down"));
    for ticket in [older, urgent] {
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
    }
    assert_eq!(world.tick(), [older, urgent]);
    assert!(world.started_a_job(older), "the first to ask has the slot");
}

/// worker.md section 6a: a review worker connected that has sent no
/// `capacity` yet has a job cap of zero, not none: after a restart the job it
/// still runs holds a slot, and no second job is admitted over the cap its
/// `capacity.jobs` then gives. With `capacity` sent and `jobs` unset it has
/// none.
#[test]
fn a_review_worker_that_has_sent_no_capacity_admits_no_job() {
    use yard::ports::job_runner::remote::Connection;
    use yard::service::gate::{JobAsk, Rank};
    use yard::worker::protocol::Message;
    let world = World::new("review-no-capacity");
    let review = "worker:review";
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let (stream, _) = tcp.accept().unwrap();
    let connection = Arc::new(Connection::new(review, stream));
    assert!(world.shared.workers.insert(connection.clone()));
    let ask = |ticket| JobAsk {
        ticket: Some(TicketId(ticket)),
        repo: "example/repo".to_string(),
        fix: false,
    };
    let rank = |ticket| Rank {
        level: yard::types::Priority::Normal,
        not_fix: true,
        fixes_main_at: None,
        urgent_at: None,
        unclaimed: false,
        claimed_at: None,
        ticket: TicketId(ticket),
    };
    let take = |ticket: i64, key: &str| {
        world
            .shared
            .slots(review)
            .take_job(key, &ask(ticket), rank(ticket), &Default::default())
    };
    // The job from before the restart holds a slot.
    world.shared.slots(review).reserve_job("old", None, ask(1));
    yard::dispatcher::apply_review_job_cap(&world.shared);
    let caps =
        yard::dispatcher::job_caps(&world.store, world.config(), &world.shared, review, 0).unwrap();
    assert_eq!(caps.cap, Some(0));
    assert!(take(2, "new").is_err(), "no job over an unknown cap");
    // Its capacity gives two: one more job fits, and no more.
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: Some(2),
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    yard::dispatcher::apply_review_job_cap(&world.shared);
    assert!(take(2, "new").is_ok());
    assert!(take(3, "third").is_err());
    // With `capacity` sent and no `jobs`, there is no cap.
    connection.receive(Message::Capacity {
        lanes: None,
        builds: None,
        jobs: None,
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    });
    yard::dispatcher::apply_review_job_cap(&world.shared);
    assert!(take(3, "third").is_ok());
}

/// D-340-3: a pass reading the review worker's `capacity.jobs` cannot apply
/// that reading after a newer one was applied. The test holds the caps lock as
/// a pass in the middle of its read-and-set does: an older pass started now
/// must wait for it, then read the newer `capacity`.
#[test]
fn an_older_review_cap_reading_does_not_overwrite_a_newer_one() {
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use yard::ports::job_runner::remote::Connection;
    use yard::service::gate::{JobAsk, Rank};
    use yard::worker::protocol::Message;
    let world = World::new("review-cap-interleave");
    let review = "worker:review";
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let _peer = std::net::TcpStream::connect(tcp.local_addr().unwrap()).unwrap();
    let connection = Arc::new(Connection::new(review, tcp.accept().unwrap().0));
    assert!(world.shared.workers.insert(connection.clone()));
    let capacity = |jobs| Message::Capacity {
        lanes: None,
        builds: None,
        jobs: Some(jobs),
        repos: Vec::new(),
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
    };
    let take = |ticket: i64, key: &str| {
        world.shared.slots(review).take_job(
            key,
            &JobAsk {
                ticket: Some(TicketId(ticket)),
                repo: "example/repo".to_string(),
                fix: false,
            },
            Rank {
                level: yard::types::Priority::Normal,
                not_fix: true,
                fixes_main_at: None,
                urgent_at: None,
                unclaimed: false,
                claimed_at: None,
                ticket: TicketId(ticket),
            },
            &Default::default(),
        )
    };
    connection.receive(capacity(2));
    yard::dispatcher::apply_review_job_cap(&world.shared);

    let held = world.shared.caps_guard();
    let (done, finished) = channel();
    let older = {
        let shared = world.shared.clone();
        std::thread::spawn(move || {
            yard::dispatcher::apply_review_job_cap(&shared);
            done.send(()).unwrap();
        })
    };
    assert_eq!(
        finished.recv_timeout(Duration::from_millis(300)),
        Err(RecvTimeoutError::Timeout),
        "a pass read and set the cap while another held the caps lock"
    );
    // The worker lowers its ceiling and that is applied before the older
    // pass goes on.
    connection.receive(capacity(1));
    world.shared.slots(review).set_job_caps(Some(1), Some(1));
    drop(held);
    older.join().unwrap();

    assert!(take(1, "first").is_ok());
    assert!(
        take(2, "second").is_err(),
        "the older reading restored jobs=2"
    );
}

/// worker.md section 6a: after a restart the model jobs running count
/// first; with the cap full no job is admitted.
#[test]
fn after_a_restart_a_running_job_fills_the_job_cap_and_none_is_admitted() {
    let mut world = job_world("restart-jobs", 2, Some(1));
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    world
        .store
        .claim(a, "run@lane-host", Duration::from_secs(3600))
        .unwrap();
    let key = world.running_build(a);
    {
        let jobs = world.lanes.jobs.lock().unwrap();
        yard::service::reserve_unfinished(
            &world.store,
            world.config(),
            "lane-host",
            &world.shared,
            &*jobs,
            None,
            Some(&[]),
        )
        .unwrap();
    }
    let slots = world.shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 1);

    world.shared.lock().running.insert(a);
    let b = world.ticket("b", TicketKind::Task);
    assert_eq!(world.tick(), [b]);
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert!(!world.started_a_job(b));
    assert_eq!(slots.job_tickets(), std::collections::BTreeSet::from([a]));

    let _ = key;
}

/// After a restart a pending job whose stop fails holds its job slot until
/// it is stopped.
#[test]
fn after_a_restart_a_pending_job_holds_its_job_slot_until_stopped() {
    let world = job_world("restart-pending", 2, Some(1));
    let c = world.ticket("c", TicketKind::Task);
    let run = world.store.start_run(c, "lane-host").unwrap();
    let pending = world.store.new_job(run, c, JobKind::Build).unwrap();
    let shared = Shared::new(1);
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.fail_next_stop();
    let listed = [yard::worker::protocol::JobEntry {
        key: pending.key.clone(),
        state: yard::worker::protocol::JobDirState::Pending,
        tools: None,
    }];
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        Some(&listed),
        Some(&[]),
    )
    .unwrap();
    let fresh = shared.slots("lane-host");
    assert!(
        fresh.job_tickets().contains(&c),
        "the pending job keeps its slot"
    );
    yard::service::stop_jobs(&world.store, "lane-host", &shared, &*jobs, c, None).unwrap();
    assert!(!fresh.job_tickets().contains(&c), "the stop frees it");
}

/// worker.md section 5: a job its worker lists `lost` (its supervisor died
/// with no `exit`) holds no slot after a restart, beside one listed running
/// that does. It is not ended as not started: its wait ends it `lost`.
#[test]
fn after_a_restart_a_job_listed_lost_holds_no_slot() {
    use yard::worker::protocol::{JobDirState, JobEntry};
    let world = job_world("restart-lost", 2, Some(2));
    let job = |name: &str| {
        let ticket = world.ticket(name, TicketKind::Task);
        let run = world.store.start_run(ticket, "lane-host").unwrap();
        let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
        (ticket, job.key)
    };
    let (running, running_key) = job("running");
    let (lost, lost_key) = job("lost");
    let shared = Shared::new(2);
    let jobs = world.lanes.jobs.lock().unwrap();
    let listed = [
        JobEntry {
            key: running_key,
            state: JobDirState::Running,
            tools: None,
        },
        JobEntry {
            key: lost_key.clone(),
            state: JobDirState::Lost,
            tools: None,
        },
    ];
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        Some(&listed),
        Some(&[]),
    )
    .unwrap();
    let slots = shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 1);
    assert_eq!(
        slots.job_tickets(),
        std::collections::BTreeSet::from([running])
    );
    assert!(!slots.job_tickets().contains(&lost));
    let unfinished = world.store.unfinished_jobs_on("lane-host").unwrap();
    assert!(
        unfinished.iter().any(|job| job.key == lost_key),
        "the lost job is left for its wait to end"
    );
}

/// One lane, and milestones so a ticket filed later can sort ahead of an
/// older one in order.md's order.
fn one_lane(name: &str) -> World {
    let world = World::with(name, |text| {
        text.replacen("lanes = 2\n", "lanes = 1\n", 1).replacen(
            "ci_start_minutes = 15\n",
            "ci_start_minutes = 15\nmilestones = [\"v1\", \"v2\"]\n",
            1,
        )
    });
    world.pending_ci();
    world
}

/// worker.md section 6a: a ticket parked past its lease and then unparked
/// takes the next lane ahead of a ready ticket of its priority that
/// order.md puts first, and behind an urgent one.
#[test]
fn an_unparked_ticket_whose_claim_lapsed_resumes_ahead_of_new_work() {
    let mut world = one_lane("resume-lapsed");
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    park(&world, a, "job_failed");
    world.clock.advance(Duration::from_secs(3 * 60 * 60));
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), []);
    world.ask(&["unpark", &a.to_string(), "--by", "flywheel"]);

    let ready = world.ticket("ready", TicketKind::Task);
    world.store.set_milestone(ready, Some("v1")).unwrap();
    let urgent = world.ticket("urgent", TicketKind::Task);
    set_priority(&world, urgent, "urgent", Some("a user is down"));
    assert_eq!(world.tick(), [urgent]);

    park(&world, urgent, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a]);
    park(&world, a, "job_failed");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [ready]);
}

/// While main is red, its `fixes_main` ticket goes ahead of a placed urgent
/// ticket though it was never placed.
#[test]
fn with_main_red_an_unplaced_fix_goes_before_a_placed_urgent_ticket() {
    let mut world = one_lane("resume-fix");
    let placed = world.ticket("placed", TicketKind::Task);
    set_priority(&world, placed, "urgent", Some("a user is down"));
    assert_eq!(world.tick(), [placed]);
    park(&world, placed, "job_failed");
    world.ask(&["unpark", &placed.to_string(), "--by", "flywheel"]);

    let fix = world.ticket("fix", TicketKind::Task);
    mark_fixes_main(&world, fix, "main is red");
    world.lanes.green.store(false, Ordering::SeqCst);
    world.store.record_main("example/widgets", true).unwrap();
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [fix]);
}

/// A placed urgent ticket goes ahead of an unplaced one whose `urgent` was
/// set earlier.
#[test]
fn a_placed_urgent_ticket_goes_before_an_unplaced_one_marked_earlier() {
    let mut world = one_lane("resume-urgent");
    let placed = world.ticket("placed", TicketKind::Task);
    assert_eq!(world.tick(), [placed]);
    park(&world, placed, "job_failed");

    let earlier = world.ticket("earlier", TicketKind::Task);
    set_priority(&world, earlier, "urgent", Some("set first"));
    world.clock.advance(Duration::from_secs(1));
    set_priority(&world, placed, "urgent", Some("set second"));
    world.ask(&["unpark", &placed.to_string(), "--by", "flywheel"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [placed]);
}

/// A placed ticket never parked waits from its placement: placed before
/// another ticket's unpark, it takes the lane first, whatever the ids.
#[test]
fn a_ticket_never_parked_is_ordered_by_its_placement_against_an_unpark() {
    let mut world = one_lane("resume-placement");
    let unparked = world.ticket("unparked", TicketKind::Task);
    assert_eq!(world.tick(), [unparked]);
    park(&world, unparked, "job_failed");
    let placed = world.ticket("placed", TicketKind::Task);
    assert_eq!(world.tick(), [placed]);
    // The unpark comes after the placement, with the lane taken.
    world.clock.advance(Duration::from_secs(60));
    world.ask(&["unpark", &unparked.to_string(), "--by", "flywheel"]);
    // Both claims lapse; neither is parked.
    world.clock.advance(Duration::from_secs(3 * 60 * 60));
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), []);
    assert_eq!(world.tick(), [placed]);
}

/// worker.md section 6a: a close runs no job, so it needs neither a job
/// slot nor a build slot.
#[test]
fn a_close_needs_neither_a_job_slot_nor_a_build_slot() {
    let mut world = job_world("close-no-slot", 3, Some(1));
    world.pending_ci();
    let [a, closing] = ["a", "closing"].map(|title| world.ticket(title, TicketKind::Task));
    world.running_jobs(&[a]);
    world.ask(&["caps", "--host", "lane-host", "--builds", "1"]);
    let slots = world.shared.slots("lane-host");
    assert_eq!((slots.jobs_in_use(), slots.in_use()), (1, 1));

    world.ask(&[
        "ticket",
        "close",
        &closing.to_string(),
        "--note",
        "dup",
        "--by",
        "surveyor",
    ]);
    assert_eq!(world.tick(), [closing]);
    assert_eq!(world.last_event(closing), "after_merge.done");
    assert!(!world.started_a_job(closing));
}

/// A lane whose review, behaviour or verify job runs on the review worker
/// is not waiting for a job: the review worker's slots count it.
#[test]
fn a_lane_whose_job_runs_on_the_review_worker_is_not_waiting() {
    let world = job_world("waiting-review", 2, None);
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    for ticket in [a, b] {
        world
            .store
            .claim(ticket, "run@lane-host", Duration::from_secs(3600))
            .unwrap();
    }
    world.shared.slots("worker:review").reserve_job(
        "a-review",
        None,
        yard::service::gate::JobAsk {
            ticket: Some(a),
            repo: "example/widgets".to_string(),
            fix: false,
        },
    );
    let status = world.ask(&["status"]);
    assert_eq!(
        status.value["lanes"],
        json!({"in_use": 2, "cap": 2, "waiting": 1})
    );
}

/// After a restart a fix of a red main that ran over a role's cap keeps its
/// repo's exemption: a second fix of the repo is held, though the host's
/// ceiling has room.
#[test]
fn after_a_restart_a_fix_over_the_role_cap_keeps_its_repos_exemption() {
    let world = job_world("restart-fix", 2, Some(1));
    let [a, b] = ["a", "b"].map(|title| world.ticket(title, TicketKind::Task));
    for ticket in [a, b] {
        world
            .store
            .set_fixes_main(ticket, true, "surveyor", Some("main is red"))
            .unwrap();
    }
    world.store.record_main("example/widgets", true).unwrap();
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    jobs.start(
        &job.key,
        &JobSpec {
            models: None,
            command: None,
            quota: Default::default(),
            not_harness: Vec::new(),
            head: None,
            builds: None,
            token: None,
            ticket: a,
            ticket_kind: TicketKind::Task,
            kind: JobKind::Build,
            worktree: PathBuf::from("w"),
            brief: String::new(),
            revision: 1,
            findings: Vec::new(),
            authors: Vec::new(),
            builder: None,
            tier: Tier::Normal,
            repair: None,
            conflict: None,
            merge_review: None,
            activation: None,
            docs: String::new(),
            lane: Default::default(),
            token_limit: None,
            slot: None,
        },
    )
    .unwrap();
    let shared = Shared::new(1);
    yard::service::reserve_unfinished(
        &world.store,
        world.config(),
        "lane-host",
        &shared,
        &*jobs,
        None,
        Some(&[]),
    )
    .unwrap();
    let slots = shared.slots("lane-host");
    assert_eq!(slots.jobs_in_use(), 1);
    // The role's cap is 1, the host's ceiling 2.
    slots.set_job_caps(Some(1), Some(2));
    let effective = world.store.effective_priorities().unwrap();
    let (ask, rank) = yard::service::gate::job_ask_in(&world.store, b, &effective)
        .unwrap()
        .unwrap();
    assert!(ask.fix);
    assert!(
        slots
            .take_job("second-fix", &ask, rank, &Default::default())
            .is_err(),
        "one fix per repo over the cap"
    );
}

/// An owner's stop completed outside a pass frees a review's slot on the
/// review worker, not only on the ticket's host.
#[test]
fn a_stop_outside_a_pass_frees_the_review_workers_job_slot() {
    let world = job_world("stop-review", 2, None);
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let review = world.store.new_job(run, a, JobKind::Review).unwrap();
    world
        .store
        .order_review(&review.key, &yard::types::CommitSha("c1".to_string()))
        .unwrap();
    let slots = world.shared.slots("worker:review");
    slots.reserve_job(
        &review.key,
        None,
        yard::service::gate::JobAsk {
            ticket: Some(a),
            repo: "example/widgets".to_string(),
            fix: false,
        },
    );
    assert_eq!(slots.jobs_in_use(), 1);
    let jobs = world.lanes.jobs.lock().unwrap();
    yard::service::stop_jobs(&world.store, "lane-host", &world.shared, &*jobs, a, None).unwrap();
    assert_eq!(slots.jobs_in_use(), 0);
}

/// `docs/design/pipeline.md`, P4: a reviewer job's token, minted at its
/// launch, runs `yard job end` on that one job and nothing else, under every
/// `enforce` value; it is refused another job's end, and dies once its job
/// has ended.
#[test]
fn a_reviewer_token_ends_its_own_job_and_runs_nothing_else() {
    use yard::ports::job_runner::{JobKind, JobState};
    for enforce in ["off", "warn", "on"] {
        let world = enforcing(&format!("reviewer-token-{enforce}"), enforce);
        let a = world.ticket("a", TicketKind::Task);
        let holder = "run@lane-host";
        world
            .store
            .claim(a, holder, Duration::from_secs(3600))
            .unwrap();
        let run = world.store.start_run(a, "lane-host").unwrap();
        let review = world.store.new_job(run, a, JobKind::Review).unwrap();
        let other = world.store.new_job(run, a, JobKind::Behaviour).unwrap();
        let mint = |token: &str, key: &str| {
            let hash = yard::service::actor::hash(token);
            let row = world
                .store
                .issue_reviewer_token(a, holder, &hash, key)
                .unwrap();
            assert_eq!(row.identity, format!("reviewer:{a}"));
            token.to_string()
        };
        let token = mint("yard_reviewer_own", &review.key);
        mint("yard_reviewer_other", &other.key);
        let ask = |args: &[&str], stdin: &str| {
            let cli = Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args)).unwrap();
            let request = Request {
                command: cli.command,
                stdin: stdin.to_string(),
                token: Some(token.clone()),
            };
            world.server().answer_from(&request, own() + 3)
        };
        let id = a.to_string();
        let others: [&[&str]; 9] = [
            &["ticket", "show", &id],
            &["ticket", "list"],
            &["status"],
            &[
                "post",
                "--from",
                "x",
                "--to",
                "owner",
                "--kind",
                "note",
                "--text-file",
                "-",
            ],
            &["unpark", &id, "--by", "x"],
            &["gh-token", "--repo", "example/widgets", "--read-only"],
            &["job", "stop", &id, "--by", "x", "--why", "x"],
            &["run", &id],
            &["lane", "stop", &id, "--why", "x"],
        ];
        for args in others {
            let error = refusal(ask(args, "text"));
            assert!(
                error.contains("anything but `yard job end`"),
                "{enforce} {args:?}: {error}"
            );
        }
        let none = r#"{"findings": []}"#;
        fn end(job: &str) -> [&str; 7] {
            ["job", "end", "approved", "--form", "-", "--job", job]
        }
        // Another job's end: refused, nothing recorded.
        let error = refusal(ask(&end(&other.key), none));
        assert!(
            error.contains("a job ends only itself"),
            "{enforce}: {error}"
        );
        assert_eq!(world.store.handoff(other.id).unwrap(), None);
        // Its own: recorded, with the findings in the form.
        let recorded = ask(&end(&review.key), none);
        assert!(
            matches!(recorded, Response::Ok(_)),
            "{enforce}: {recorded:?}"
        );
        assert!(world.store.handoff(review.id).unwrap().is_some());
        // Once the job has ended, the token is dead.
        world
            .store
            .finish_job(review.id, JobState::Succeeded, "log", None)
            .unwrap();
        let error = refusal(ask(&["status"], ""));
        assert!(
            error == "unauthorized" || error.contains("anything but `yard job end`"),
            "{enforce}: {error}"
        );
        let error = refusal(ask(&end(&review.key), none));
        assert!(
            error == "unauthorized" || error.contains("already recorded"),
            "{enforce}: {error}"
        );
    }
}

/// Order O7 (`docs/design/order.md`, Amendment 2026-12-09): `example/widgets`
/// names `release.yml` as the workflow whose runs hold its merges, with
/// `more` added to the table.
fn release_world(name: &str, more: &str) -> World {
    World::with(name, |text| {
        text.replace("lanes = 2", "lanes = 3")
            .replace("builds = 1", "builds = 3")
            + "\n[repos.\"example/widgets\".release_hold]\nworkflow = \"release.yml\"\n"
            + more
    })
}

/// How long until the release runs are read again.
const RELEASE_READ: Duration = yard::dispatcher::release::READ_EVERY;

/// Put run `id` of `release.yml` on main, created `id` seconds in, completed
/// with `conclusion`, or running with none; its jobs are `jobs`.
fn release_run(
    world: &World,
    id: i64,
    event: &str,
    conclusion: Option<&str>,
    jobs: &[(&str, &str)],
) {
    let github = world.lanes.github.lock().unwrap();
    github.put_workflow_run(
        "release.yml",
        yard::ports::github::WorkflowRun {
            id,
            attempt: 1,
            event: event.to_string(),
            branch: "main".to_string(),
            status: match conclusion {
                Some(_) => "completed",
                None => "in_progress",
            }
            .to_string(),
            conclusion: conclusion.map(str::to_string),
            created_at: Timestamp(id * 1000),
            url: format!("https://github.com/example/widgets/actions/runs/{id}"),
        },
    );
    github.set_run_jobs(
        yard::ports::github::RunAttempt {
            run: id,
            attempt: 1,
        },
        jobs,
    );
}

/// The tickets holding `release:example/widgets`, when it is open.
fn release_holders(world: &World) -> Option<Vec<TicketId>> {
    let open = world.store.open_conditions().unwrap();
    let release = open
        .into_iter()
        .find(|c| c.name == "release:example/widgets");
    release.map(|condition| condition.tickets)
}

/// The reason and cause `ticket` waits with now.
fn waits_with(world: &World, ticket: TicketId) -> (String, Option<String>) {
    let wait = world
        .store
        .open_wait(ticket)
        .unwrap()
        .expect("no open wait");
    (wait.reason, wait.cause)
}

/// The `cause` of each `main.hold_passed` on `ticket`.
fn hold_causes(world: &World, ticket: TicketId) -> Vec<String> {
    let events = world.store.events(ticket).unwrap();
    events
        .iter()
        .filter(|event| event.name == "main.hold_passed")
        .map(|event| event.payload["cause"].as_str().unwrap().to_string())
        .collect()
}

/// `yardd`'s posts to flywheel of `kind`.
fn to_flywheel(world: &World, kind: yard::store::PostKind) -> Vec<yard::store::Post> {
    let mut posts = world.store.posts_since(Timestamp(0)).unwrap();
    posts
        .retain(|post| post.kind == kind && post.sender == "yardd" && post.addressee == "flywheel");
    posts
}

/// `ticket` starts on a red release run, builds, passes its checks and
/// waits at its merge.
fn held_at_merge(world: &mut World, ticket: TicketId) {
    assert!(world.tick().contains(&ticket));
    pr_green(world, ticket);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(ticket), "review.done");
}

/// A marked ticket starts, passes its checks and merges through the hold.
fn fix_merges(world: &mut World, title: &str) -> TicketId {
    let fix = world.ticket(title, TicketKind::Task);
    mark_fixes_main(world, fix, "the nightly fails to publish");
    world.clock.advance(WAIT);
    assert!(world.tick().contains(&fix));
    pr_green(world, fix);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(fix), "after_merge.done");
    fix
}

#[test]
fn a_red_release_run_holds_unmarked_merges_and_lets_each_marked_fix_through() {
    let mut world = release_world("release-red", "");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("build", "success"), ("publish", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);
    assert_eq!(
        waits_with(&world, a),
        ("merge".to_string(), Some("release_red".to_string()))
    );
    assert_eq!(release_holders(&world), Some(vec![a]));

    // Two fixes, marked one after the other, each merge through the hold.
    let first = fix_merges(&mut world, "fix");
    let second = fix_merges(&mut world, "second fix");
    for fix in [first, second] {
        assert_eq!(hold_passed(&world, fix), ["merge"]);
        assert_eq!(hold_causes(&world, fix), ["release"]);
    }
    assert_eq!(
        reports(&world),
        [first, second].map(|fix| format!(
            "{fix} merged while the release run is red, as its fix (marked by surveyor: the nightly fails to publish)"
        ))
    );
    // A fix's merge does not end the hold.
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "review.done");
    assert_eq!(release_holders(&world), Some(vec![a]));
}

#[test]
fn a_later_counting_run_that_passes_ends_the_hold_and_the_held_ticket_merges() {
    let mut world = release_world("release-green", "");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("build", "success"), ("publish", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);

    // flywheel is told at once, with the run, linked, and its failed jobs.
    let alerts = to_flywheel(&world, yard::store::PostKind::Alert);
    assert_eq!(alerts.len(), 1, "{alerts:?}");
    assert_eq!(
        alerts[0].headline.as_deref(),
        Some("The nightly release is red on example/widgets, so merges are held")
    );
    assert!(
        alerts[0]
            .body
            .contains("Run 1 (https://github.com/example/widgets/actions/runs/1) failed: publish."),
        "{}",
        alerts[0].body
    );
    let status = world.ask(&["status"]);
    assert!(
        status
            .text
            .contains("repo example/widgets:\n  release: red since ")
            && status.text.contains(", run 1, 1 merges held"),
        "{}",
        status.text
    );
    assert_eq!(status.value["release"][0]["state"], "red");

    // A later dispatched run passes: the hold ends and the ticket merges.
    release_run(
        &world,
        2,
        "workflow_dispatch",
        Some("success"),
        &[("build", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(release_holders(&world), None);
    let closed: Vec<String> = world
        .store
        .posts_since(Timestamp(0))
        .unwrap()
        .into_iter()
        .filter(|post| post.kind == yard::store::PostKind::Closed && post.sender == "yardd")
        .map(|post| post.body)
        .collect();
    assert!(
        closed.contains(&"A release run passed on example/widgets. Merges go on.".to_string()),
        "{closed:?}"
    );
    assert!(
        world.ask(&["status"]).text.contains("release: green"),
        "{}",
        world.ask(&["status"]).text
    );
}

#[test]
fn a_green_run_that_skipped_the_named_jobs_does_not_end_the_hold() {
    let mut world = release_world("release-skipped", "jobs = [\"preflight\"]\n");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("preflight", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);

    // The nightly found main unchanged and skipped its work: still held.
    release_run(
        &world,
        2,
        "schedule",
        Some("success"),
        &[("preflight", "skipped")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "review.done");
    assert_eq!(release_holders(&world), Some(vec![a]));

    // A rerun of the first that passes, with its work done, ends it.
    {
        let github = world.lanes.github.lock().unwrap();
        github.put_workflow_run(
            "release.yml",
            yard::ports::github::WorkflowRun {
                id: 1,
                attempt: 2,
                event: "schedule".to_string(),
                branch: "main".to_string(),
                status: "completed".to_string(),
                conclusion: Some("success".to_string()),
                created_at: Timestamp(1000),
                url: String::new(),
            },
        );
        // The skipped one is gone from the listing; the rerun is newest.
        github.put_workflow_run(
            "release.yml",
            yard::ports::github::WorkflowRun {
                id: 2,
                attempt: 1,
                event: "push".to_string(),
                branch: "main".to_string(),
                status: "completed".to_string(),
                conclusion: Some("success".to_string()),
                created_at: Timestamp(2000),
                url: String::new(),
            },
        );
        github.set_run_jobs(
            yard::ports::github::RunAttempt { run: 1, attempt: 2 },
            &[("preflight", "success")],
        );
    }
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn a_head_that_fails_its_own_checks_during_the_hold_goes_to_its_rerun_and_park_as_on_any_day() {
    let mut world = release_world("release-fix-round", "");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("publish", "failure")],
    );
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    let head = world
        .lanes
        .git
        .lock()
        .unwrap()
        .pushed()
        .last()
        .cloned()
        .unwrap();
    let failed = FakeGitHub::snapshot(&head, CheckState::Failed);
    world
        .lanes
        .github
        .lock()
        .unwrap()
        .set_pr(yard::types::PrNumber(1), failed)
        .unwrap();
    world.clock.advance(WAIT);
    world.tick();
    // It goes on as on any day: its failed checks are rerun, not waited on.
    assert_eq!(
        world.lanes.github.lock().unwrap().reruns(),
        std::slice::from_ref(&head)
    );
    assert_ne!(waits_with(&world, a).0, "main_red");
    // The rerun fails too: it parks `ci_failed` for flywheel, as on a green
    // day, and never waits on the release run or on main.
    let failed = FakeGitHub::snapshot_at(&head, CheckState::Failed, 2);
    world
        .lanes
        .github
        .lock()
        .unwrap()
        .set_pr(yard::types::PrNumber(1), failed)
        .unwrap();
    world.clock.advance(WAIT);
    world.tick();
    let events = world.store.events(a).unwrap();
    let park = events
        .iter()
        .rfind(|event| event.name == "parked")
        .expect("no park");
    assert_eq!(park.payload["reason"], "ci_failed");
    assert_eq!(release_holders(&world), Some(vec![]));
    assert_eq!(main_holders(&world), None);
}

#[test]
fn with_main_red_and_the_release_run_red_an_unmarked_ticket_merges_once_both_clear() {
    let mut world = release_world("release-and-main", "");
    release_run(
        &world,
        1,
        "schedule",
        Some("failure"),
        &[("publish", "failure")],
    );
    world.pending_ci();
    world.lanes.green.store(false, Ordering::SeqCst);
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);
    assert_eq!(waits_with(&world, a).0, "main_red");

    // Main is green; the release run is still red.
    world.lanes.green.store(true, Ordering::SeqCst);
    world.clock.advance(WAIT);
    world.tick();
    assert_eq!(world.last_event(a), "review.done");
    assert_eq!(
        waits_with(&world, a),
        ("merge".to_string(), Some("release_red".to_string()))
    );

    release_run(
        &world,
        2,
        "schedule",
        Some("success"),
        &[("publish", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
}

#[test]
fn before_the_first_read_no_unmarked_ticket_merges_and_a_failed_read_keeps_the_last_state() {
    let mut world = release_world("release-unread", "");
    world.lanes.github.lock().unwrap().fail_workflow_reads(true);
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    held_at_merge(&mut world, a);
    assert_eq!(
        waits_with(&world, a),
        ("merge".to_string(), Some("release_red".to_string()))
    );
    let status = world.ask(&["status"]).text;
    assert!(status.contains("release: not read yet"), "{status}");
    // The failed read is the `github` condition's.
    let open_names = |world: &World| -> Vec<String> {
        let open = world.store.open_conditions().unwrap();
        open.into_iter().map(|c| c.name).collect()
    };
    let names = open_names(&world);
    assert!(
        names.contains(&"github:example/widgets".to_string()),
        "{names:?}"
    );
    assert!(names.contains(&"github".to_string()), "{names:?}");

    // The first read succeeds and finds the nightly green.
    world
        .lanes
        .github
        .lock()
        .unwrap()
        .fail_workflow_reads(false);
    release_run(
        &world,
        1,
        "schedule",
        Some("success"),
        &[("publish", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    let names = open_names(&world);
    assert!(
        !names.contains(&"github:example/widgets".to_string()),
        "{names:?}"
    );
    assert!(!names.contains(&"github".to_string()), "{names:?}");

    // The next nightly fails; a read that fails after it keeps it red,
    // though a later run has passed meanwhile.
    release_run(
        &world,
        2,
        "schedule",
        Some("failure"),
        &[("publish", "failure")],
    );
    world.clock.advance(RELEASE_READ);
    let b = world.ticket("b", TicketKind::Task);
    held_at_merge(&mut world, b);
    world.lanes.github.lock().unwrap().fail_workflow_reads(true);
    release_run(
        &world,
        3,
        "schedule",
        Some("success"),
        &[("publish", "success")],
    );
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(b), "review.done");
    assert_eq!(release_holders(&world), Some(vec![b]));
}

#[test]
fn a_repo_with_no_release_hold_makes_neither_read_and_merges_as_before() {
    let mut world = World::new("release-none");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    pr_green(&world, a);
    world.clock.advance(RELEASE_READ);
    world.tick();
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(world.lanes.github.lock().unwrap().workflow_reads(), 0);
    assert_eq!(world.ask(&["status"]).value["release"], json!([]));
}

/// Harness 12 (F-2036): the supervisor's ask path, whole. A prompt from a
/// session goes through `Asker` to the real `yard activation permission ask`
/// with the activation's token, over the real socket to the server, which
/// stores the request and its post. The owner's answer on the store is what
/// the session gets back; and with no answer the clock passes the wait, the
/// client's next read expires the request, and the session is denied with
/// the expiry message. Nothing here fakes the ask command or its answer.
#[test]
fn a_prompt_goes_from_the_supervisor_through_yardd_to_the_owner_and_back() {
    let charter = hermetic::temp_path("perm-charter.md");
    std::fs::write(&charter, "# Coordinator\n\nCoordinate.\n").unwrap();
    let world = World::with("perm-real", |text| {
        format!(
            "{text}\n[roles.coordinator]\ncharter = {:?}\nmax_tokens_per_day = 1000000\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n",
            charter.display().to_string()
        )
    });
    let store = Store::open(&world.config().database, world.clock.clone())
        .unwrap()
        .with_routing(world.config().park_routing());
    let root = store
        .new_post(&yard::store::NewPost {
            sender: "coordinator".to_string(),
            addressee: Some("owner".to_string()),
            kind: yard::store::PostKind::Note,
            ticket: None,
            reply_to: None,
            body: "go".to_string(),
        })
        .unwrap();
    let subject = yard::store::Subject::parse(&format!("post:{}", root.id)).unwrap();
    let id = store
        .start_activation("coordinator", subject, "admin")
        .unwrap()
        .id;
    store
        .mark_running(
            id,
            &yard::store::Started {
                key: "act-1".to_string(),
                model: None,
                family: None,
                brief_bytes: 0,
                stable_bytes: 0,
                stable_hash: "0".repeat(16),
                lessons_applied: vec![],
                lessons_left_out: vec![],
                resumes: None,
            },
        )
        .unwrap();
    let token = "yard_activation_perm";
    store
        .issue_activation_token(
            id,
            "coordinator",
            &yard::service::actor::hash(token),
            Timestamp(i64::MAX),
        )
        .unwrap();

    // A role's session reaches yardd as its own user, which a test cannot
    // be: the network API takes the same token, on the same commands.
    let listener = yard::service::console::bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let console = yard::service::console::Console {
        config: world.config().clone().into(),
        clock: world.clock.clone(),
        shared: world.shared.clone(),
        lanes: world.lanes.clone(),
        timeout: Duration::from_secs(30),
    };
    std::thread::spawn(move || console.serve(listener));

    let job_dir = world.dir.join("job");
    std::fs::create_dir_all(&job_dir).unwrap();
    let wait = world.config().owner.permission_wait_secs;
    let asker = || {
        let order = yard::ports::job_runner::permission::PermissionOrder {
            wait_secs: wait,
            ask: Some(
                [
                    "env",
                    &format!("YARD_TOKEN={token}"),
                    &format!("YARD_URL={url}"),
                    env!("CARGO_BIN_EXE_yard"),
                    "activation",
                    "permission",
                    "ask",
                    "--json",
                ]
                .map(str::to_string)
                .to_vec(),
            ),
        };
        yard::ports::job_runner::permission::Asker {
            dir: job_dir.clone(),
            order,
            redactor: yard::session_log::Redactor::new(
                &yard::session_log::LogRules::default(),
                vec![],
                None,
            )
            .unwrap(),
            handle: harness::Handle::default(),
            reason: Arc::new(Mutex::new("I need the build gone".to_string())),
            cutoff: yard::ports::job_runner::permission::CUTOFF,
        }
    };
    let waiting = |count: i64| {
        wait_until("the request is stored", || {
            store
                .permission_events()
                .unwrap()
                .iter()
                .filter(|event| event.0 == "permission.asked")
                .count() as i64
                >= count
        });
        count
    };

    // The owner allows the first.
    let first = std::thread::spawn({
        let asker = asker();
        move || asker.answer(&json!({"tool_name": "Bash", "input": {"command": "rm -rf build"}}))
    });
    let one = waiting(1);
    let request = store.permission_request(one).unwrap();
    assert_eq!(
        (request.state.as_str(), request.activation),
        ("waiting", id)
    );
    assert_eq!(request.reason, "I need the build gone");
    store
        .answer_permission(one, true, None, "owner")
        .expect("the owner's answer");
    assert_eq!(
        first.join().unwrap(),
        json!({"behavior": "allow", "updatedInput": {"command": "rm -rf build"}})
    );

    // Nobody answers the second: the wait passes.
    let second = std::thread::spawn({
        let asker = asker();
        move || asker.answer(&json!({"tool_name": "Bash", "input": {"command": "ls"}}))
    });
    let two = waiting(2);
    assert_eq!(store.permission_request(two).unwrap().state, "waiting");
    world
        .clock
        .advance(Duration::from_secs(wait) + Duration::from_secs(1));
    let answer = second.join().unwrap();
    assert_eq!(answer["behavior"], "deny");
    assert_eq!(
        answer["message"],
        yard::ports::job_runner::permission::expired_message(wait, None)
    );
    let kept = store.permission_request(two).unwrap();
    assert_eq!(
        (kept.state.as_str(), kept.why.as_deref()),
        ("expired", Some("timeout"))
    );
    let events: Vec<String> = store
        .permission_events()
        .unwrap()
        .into_iter()
        .map(|event| event.0)
        .collect();
    assert_eq!(
        events,
        [
            "permission.asked",
            "permission.answered",
            "permission.asked",
            "permission.expired"
        ]
    );
    let _ = std::fs::remove_file(&charter);
}

/// The refusal every way a job starts gives a ticket marked `run`.
const RUN_MARKED: &str = "t-2 is marked run: roles work it by hand; clear the mark to start a \
                          job (`yard ticket mark t-2 run --clear`)";

/// parks.md, "Tickets no lane works" (t-378): a ticket marked `run`, whose
/// blocker has closed, is never placed or given a pass, by the dispatcher or
/// by `yard run` and `yard claim`, which write nothing; an unpark records
/// itself and starts nothing; `--clear` puts it back on the ready list.
#[test]
fn a_ticket_marked_run_is_never_placed_or_run_until_the_mark_is_cleared() {
    let mut world = World::new("run-mark");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    world.store.block(b, a).unwrap();

    let marked = world.ask(&["ticket", "mark", "t-2", "run"]);
    assert_eq!(marked.value["name"], "ticket.run_marked");
    assert_eq!(marked.value["payload"]["cleared"], false);
    assert!(marked.text.contains("t-2 marked run by"), "{}", marked.text);
    assert!(world.store.ticket(b).unwrap().run_mark);

    // Its blocker closes; it is still placed nowhere and run by nobody.
    assert_eq!(world.tick(), [a]);
    assert_eq!(
        world.store.ticket(a).unwrap().state,
        yard::store::TicketState::Closed
    );
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
    assert_eq!(placed_on(&world, b), None);
    assert!(world.store.ready_list().unwrap().is_empty());

    let show = world.ask(&["ticket", "show", "t-2"]);
    assert_eq!(show.value["run_mark"], true);
    assert!(
        show.text.contains("\nrun: closed by hand, no lane"),
        "{}",
        show.text
    );

    let before = world.store.events(b).unwrap().len();
    for args in [
        &["run", "t-2"][..],
        &["run", "t-2", "--host", "lane-host"],
        &[
            "claim",
            "t-2",
            "--holder",
            "run@lane-host",
            "--lease-secs",
            "60",
        ],
        &["claim", "t-2", "--holder", "someone", "--lease-secs", "60"],
    ] {
        let error = refused(&world, args);
        assert!(error.contains(RUN_MARKED), "{args:?}: {error}");
    }
    assert_eq!(world.store.events(b).unwrap().len(), before);
    assert!(!world.store.is_claimed(b).unwrap());

    // A park, then an unpark: recorded, and nothing starts.
    park(&world, b, "job_failed");
    world.ask(&["unpark", "t-2", "--by", "flywheel"]);
    assert_eq!(world.last_event(b), "unparked");
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
    assert_eq!(world.last_event(b), "unparked");

    let cleared = world.ask(&["ticket", "mark", "t-2", "run", "--clear"]);
    assert_eq!(cleared.value["payload"]["cleared"], true);
    assert!(!world.store.ticket(b).unwrap().run_mark);
    assert!(
        !world
            .ask(&["ticket", "show", "t-2"])
            .text
            .contains("run: closed by hand")
    );
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b]);
}

/// D-378-1: marking a parked ticket that holds a claim releases its claim
/// and lane in the same write; its park stays open, and its unpark takes no
/// lane, which goes to the next ready ticket.
#[test]
fn marking_a_parked_held_ticket_run_frees_its_lane_and_keeps_its_park() {
    let mut world = World::new("run-mark-held");
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));
    assert_eq!(world.tick(), [a, b]);
    park(&world, a, "job_failed");
    world.ask(&["ticket", "mark", "t-1", "run"]);
    assert!(!world.store.is_claimed(a).unwrap());
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [b]);
    assert!(
        world
            .store
            .parks()
            .unwrap()
            .iter()
            .any(|park| park.ticket == a)
    );

    world.ask(&["unpark", "t-1", "--by", "flywheel"]);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [b, c]);
    assert!(!world.store.is_claimed(a).unwrap());
}

/// D-378-1: the mark is refused while a job of the ticket has not ended,
/// naming the job, and writes nothing.
#[test]
fn the_run_mark_is_refused_while_a_job_has_not_ended() {
    let world = World::new("run-mark-job");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let job = world.store.new_job(run, a, JobKind::Build).unwrap();
    let before = world.store.events(a).unwrap().len();
    let error = refused(&world, &["ticket", "mark", "t-1", "run"]);
    assert!(
        error.contains(&format!(
            "t-1 not marked run: job {} has not ended; cancel it first",
            job.id.0
        )),
        "{error}"
    );
    assert!(!world.store.ticket(a).unwrap().run_mark);
    assert_eq!(world.store.events(a).unwrap().len(), before);
}

/// D-378-1: a close pending on a ticket marked `run` does not let `yard run`
/// start its pass: the dispatcher's own close goes on, an explicit run is
/// refused and writes nothing, no wait row included.
#[test]
fn a_pending_close_does_not_let_yard_run_past_the_run_mark() {
    let world = World::new("run-mark-pending-close");
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "run"]);
    world.ask(&["pause"]);
    world.ask(&[
        "ticket", "close", "t-1", "--note", "done", "--by", "surveyor",
    ]);
    let before = world.store.events(a).unwrap().len();
    for args in [&["run", "t-1"][..], &["run", "t-1", "--host", "lane-host"]] {
        let error = refused(&world, args);
        assert!(
            error.contains(&RUN_MARKED.replace("t-2", "t-1")),
            "{args:?}: {error}"
        );
    }
    assert_eq!(world.store.events(a).unwrap().len(), before);
    assert!(world.store.open_wait(a).unwrap().is_none());
    assert!(!world.store.is_claimed(a).unwrap());
}

/// D-378-1: marking a ticket that waits ends its open wait row, which no
/// pass visits again to end.
#[test]
fn marking_a_waiting_ticket_run_ends_its_wait() {
    let mut world = World::new("run-mark-wait");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);
    assert!(world.store.open_wait(a).unwrap().is_some());
    world.ask(&["ticket", "mark", "t-1", "run"]);
    assert!(world.store.open_wait(a).unwrap().is_none());
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), []);
    assert!(world.store.open_wait(a).unwrap().is_none());
}

/// parks.md, "Tickets no lane works": `yard ticket close` closes a ticket
/// marked `run` as any other.
#[test]
fn a_ticket_marked_run_closes_by_hand() {
    let mut world = World::new("run-mark-close");
    let a = world.ticket("a", TicketKind::Task);
    world.ask(&["ticket", "mark", "t-1", "run"]);
    world.ask(&[
        "ticket", "close", "t-1", "--note", "done", "--by", "surveyor",
    ]);
    assert_eq!(world.tick(), [a]);
    assert_eq!(world.last_event(a), "after_merge.done");
    assert_eq!(
        world.store.ticket(a).unwrap().state,
        yard::store::TicketState::Closed
    );
}
