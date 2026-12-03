//! yardd in-process: the dispatcher and the socket server over the fakes,
//! with a clock the test moves.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use clap::Parser;
use serde_json::json;

use yard::cli::{self, Cli, Output};
use yard::conductor::{ConductorError, Report};
use yard::config::Config;
use yard::dispatcher::Dispatcher;
use yard::ports::clock::fake::FakeClock;
use yard::ports::git::fake::FakeGit;
use yard::ports::github::CheckState;
use yard::ports::github::fake::FakeGitHub;
use yard::ports::job_runner::fake::FakeJobRunner;
use yard::ports::job_runner::{JobKind, JobOutput, JobRunner, JobSpec, JobState};
use yard::service::server::{Request, Response, Server};
use yard::service::{Lanes, Ports, Shared, run_pass};
use yard::store::{Caps, NewTicket, Store, TicketKind};
use yard::types::{TicketId, Tier, Timestamp};

/// Passes over the fakes. One pass at a time: each holds the fakes.
struct FakeLanes {
    config: Config,
    clock: Arc<FakeClock>,
    github: Mutex<FakeGitHub>,
    jobs: Mutex<FakeJobRunner>,
    git: Mutex<FakeGit>,
    green: AtomicBool,
    /// How many passes from now end in an error before reaching the conductor.
    errors: AtomicU32,
}

impl Lanes for FakeLanes {
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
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
        run_pass(ports, &self.config, shared, ticket)
    }

    fn main_green(&self, _repo: &str) -> Result<bool, ConductorError> {
        Ok(self.green.load(Ordering::SeqCst))
    }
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
        let dir = std::env::temp_dir().join(format!("yard-svc-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let example = include_str!("../yard.example.toml");
        let config_path = dir.join("yard.toml");
        std::fs::write(&config_path, edit(example.to_string())).unwrap();
        let config = Config::load(&config_path).unwrap();
        let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
        let store = Store::open(&config.database, clock.clone()).unwrap();
        let lanes = Arc::new(FakeLanes {
            config: config.clone(),
            clock: clock.clone(),
            github: Mutex::new(FakeGitHub::new()),
            jobs: Mutex::new(FakeJobRunner::new()),
            git: Mutex::new(FakeGit::new()),
            green: AtomicBool::new(true),
            errors: AtomicU32::new(0),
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
        let launched = self.dispatcher.tick().unwrap();
        self.dispatcher.settle();
        launched
    }

    fn server(&self) -> Server {
        Server {
            config: self.config().clone(),
            clock: self.clock.clone(),
            lanes: self.lanes.clone(),
            shared: self.shared.clone(),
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
        let events = self.store.events(ticket).unwrap();
        events.last().unwrap().name.clone()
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
    let mut world = World::new("cap");
    world.pending_ci();
    let [a, b, c] = ["a", "b", "c"].map(|title| world.ticket(title, TicketKind::Task));

    assert_eq!(world.tick(), [a, b]);
    // Both wait on CI and keep their claims, so they hold both lanes.
    assert_eq!(world.store.held_by("run@lane-host").unwrap(), [a, b]);
    assert_eq!(world.tick(), []);

    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a, b]);

    // Flywheel raises the cap in the store; the third starts.
    let caps = Caps {
        lanes: 3,
        builds: 1,
    };
    world.store.set_caps("lane-host", caps).unwrap();
    assert_eq!(world.tick(), [c]);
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
            findings: vec!["UNDECIDED: does a full widget refuse a fifth item?".to_string()],
        };
        jobs.script(JobKind::Review, JobState::Succeeded, review);
        let verify = JobOutput::Verify {
            open: vec![yard::types::FindingId(1)],
            new: Vec::new(),
            surveyor: vec![yard::types::FindingId(1)],
            preexisting: Vec::new(),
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
    assert_eq!(world.last_event(a), "findings.settled");
    assert!(world.store.decisions(a).unwrap()[0].settled());
    // The last record is no longer the park: the ticket runs on.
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
fn red_main_stops_new_launches_and_holds_merges() {
    let mut world = World::new("red");
    world.pending_ci();
    let a = world.ticket("a", TicketKind::Task);
    assert_eq!(world.tick(), [a]);

    world.lanes.green.store(false, Ordering::SeqCst);
    let b = world.ticket("b", TicketKind::Task);
    world.clock.advance(WAIT);
    {
        let github = world.lanes.github.lock().unwrap();
        let head = world
            .lanes
            .git
            .lock()
            .unwrap()
            .pushed()
            .last()
            .cloned()
            .unwrap();
        let passed = FakeGitHub::snapshot(&head, CheckState::Passed);
        github.set_pr(yard::types::PrNumber(1), passed).unwrap();
    }
    // The ticket in flight runs on and waits at the merge; b does not start.
    assert_eq!(world.tick(), [a]);
    assert_eq!(
        world.ask(&["status"]).value["red"],
        json!(["example/widgets"])
    );
    assert_eq!(world.last_event(a), "review.done");
    assert!(world.lanes.github.lock().unwrap().statuses().len() == 1);

    world.lanes.green.store(true, Ordering::SeqCst);
    world.clock.advance(WAIT);
    assert_eq!(world.tick(), [a, b]);
    assert_eq!(world.last_event(a), "after_merge.done");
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
fn the_spend_brake_stops_a_ticket_at_three_times_the_median() {
    let mut world = World::new("brake");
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
        world.store.close_ticket(merged).unwrap();
    }
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, 301);

    assert_eq!(world.tick(), []);
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["median_tokens"], 100);

    // Once unparked, the brake lets it run.
    world.ask(&["unpark", "t-4", "--by", "flywheel"]);
    assert_eq!(world.tick(), [costly]);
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

    let listener = yard::service::bind(socket).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));
    assert!(matches!(
        yard::service::bind(socket),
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
    assert!(refused.to_string().contains("--direct"), "{refused}");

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

#[test]
fn a_restart_reserves_a_slot_for_each_unfinished_build_or_check_on_its_host_the_runner_has() {
    let world = World::new("recover");
    let a = world.ticket("a", TicketKind::Task);
    let b = world.ticket("b", TicketKind::Task);
    let here = world.store.start_run(a, "lane-host").unwrap();
    let there = world.store.start_run(a, "other-host").unwrap();
    let build = world.store.new_job(here, a, JobKind::Build).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();
    let spec = JobSpec {
        ticket: a,
        kind: JobKind::Build,
        worktree: PathBuf::from("w"),
        brief: String::new(),
        findings: Vec::new(),
        authors: Vec::new(),
        tier: Tier::Normal,
        repair: None,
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
    world.store.new_job(there, a, JobKind::Check).unwrap();

    let shared = Shared::new(1);
    yard::service::reserve_unfinished(&world.store, "lane-host", &shared.slots, &*jobs).unwrap();
    assert_eq!(shared.slots.in_use(), 1);
}

#[test]
fn a_restart_stops_and_ends_an_unfinished_row_the_runner_cannot_find() {
    let world = World::new("recover-stop");
    let a = world.ticket("a", TicketKind::Task);
    let run = world.store.start_run(a, "lane-host").unwrap();
    let build = world.store.new_job(run, a, JobKind::Build).unwrap();
    let jobs = world.lanes.jobs.lock().unwrap();

    let shared = Shared::new(1);
    yard::service::reserve_unfinished(&world.store, "lane-host", &shared.slots, &*jobs).unwrap();

    // The supervisor may yet arrive, so the runner is told to stop the key
    // before anything is admitted; the row is ended and holds no slot.
    assert_eq!(jobs.stopped(), std::slice::from_ref(&build.key));
    assert_eq!(shared.slots.in_use(), 0);
    assert_eq!(world.store.unfinished_jobs(a).unwrap(), []);
    let ended = world.store.jobs(a).unwrap().pop().unwrap();
    assert_eq!(ended.state, Some(JobState::Failed));
    assert!(ended.log.unwrap().starts_with("not started"));
}

#[test]
fn the_spend_brake_stops_a_ticket_between_its_jobs() {
    let mut world = World::new("brake-jobs");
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
        world.store.close_ticket(merged).unwrap();
    }
    // Under the brake at launch; the question pass's 100 tokens, the first
    // job, put it over.
    let costly = world.ticket("costly", TicketKind::Task);
    spent(costly, 250);

    assert_eq!(world.tick(), [costly]);
    let events = world.store.events(costly).unwrap();
    let stop = events.last().unwrap();
    assert_eq!(stop.name, "spend.stopped");
    assert_eq!(stop.payload["tokens"], 350);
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

/// Poll `check` for up to five seconds.
fn wait_until(what: &str, check: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !check() {
        assert!(std::time::Instant::now() < deadline, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn a_wait_through_the_socket_returns_a_post_written_after_it_began() {
    let world = World::new("board-wait");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket).unwrap();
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
            "1\t1000000\tsurveyor\towner\tquestion\t-\t-\t{}",
            question("Which tier?")
        )
    );
    assert_eq!(got.code, 0);
    wait_until("the wait has ended", || {
        world.shared.waits.load(Ordering::SeqCst) == 0
    });
}

#[test]
fn a_wait_with_a_timeout_too_long_to_count_gets_an_error_response_through_the_socket() {
    let world = World::new("board-cap");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket).unwrap();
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
    let listener = yard::service::bind(&socket).unwrap();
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
    assert_eq!(lines[0], "topic\t1\topen\tsurveyor");
    assert!(lines[1].starts_with("1\t") && lines[2].starts_with("2\t"));
    assert_eq!(lines.len(), 3);

    let listed = yard(&["read", "--for", "owner", "--open-topics"]).unwrap();
    assert_eq!(
        listed.text,
        format!(
            "1\tquestion\t{t}\tsurveyor\tsurveyor\t{}",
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
        "surveyor",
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
    assert_eq!(new.identity, "surveyor");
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
    for name in ["lane:t-1", "owner", "admin", "roles"] {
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
        &["token", "issue", "--identity", "surveyor"],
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
    let response = ask_as(&world, &["pause"], own() + 1, Some(&token));
    lock.execute_batch("ROLLBACK").unwrap();
    assert!(matches!(response, Response::Ok(_)), "{response:?}");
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

/// Send `bytes` to `socket` and return the one line yardd answers.
fn send_raw(socket: &Path, bytes: &[u8]) -> String {
    use std::io::{BufRead, Write};
    let mut client = std::os::unix::net::UnixStream::connect(socket).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    client.write_all(bytes).unwrap();
    let mut line = String::new();
    std::io::BufReader::new(client)
        .read_line(&mut line)
        .unwrap();
    line
}

#[test]
fn a_request_over_the_limit_gets_an_error_and_is_not_buffered() {
    use std::io::{BufRead, Write};
    use yard::service::server::MAX_REQUEST;
    let world = World::new("socket-limit");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    // yardd answers once it has read the limit and closes: had it buffered
    // the rest, all 64 MiB would be written.
    let mut client = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    client
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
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
    use yard::service::server::{MAX_CONNECTIONS, REQUEST_TIMEOUT};
    let world = World::new("socket-cap");
    let socket = world.config().service.socket.clone();
    let listener = yard::service::bind(&socket).unwrap();
    let server = world.server();
    std::thread::spawn(move || server.serve(listener));

    let idle: Vec<_> = (0..MAX_CONNECTIONS)
        .map(|_| std::os::unix::net::UnixStream::connect(&socket).unwrap())
        .collect();
    let line = send_raw(&socket, b"");
    match serde_json::from_str::<Response>(&line).unwrap() {
        Response::Error(error) => assert!(error.contains("connections open"), "{error}"),
        Response::Ok(output) => panic!("answered: {output:?}"),
    }
    // Each idle one is answered with an error once its time is up.
    let started = std::time::Instant::now();
    let mut first = idle.into_iter().next().unwrap();
    first.set_read_timeout(Some(REQUEST_TIMEOUT * 2)).unwrap();
    let mut answer = String::new();
    std::io::Read::read_to_string(&mut first, &mut answer).unwrap();
    assert!(answer.contains("reading the request"), "{answer}");
    assert!(started.elapsed() < REQUEST_TIMEOUT + Duration::from_secs(2));
}

#[test]
fn bind_makes_its_directory_closed_to_others_and_the_socket_0660() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("socket-mode");
    let socket = world.dir.join("run/yard/yardd.sock");
    let _listener = yard::service::bind(&socket).unwrap();
    let dir = socket.parent().unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(dir) & 0o007, 0, "{:o}", mode(dir));
    assert_eq!(mode(&socket), 0o660);
    let left: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().collect();
    assert_eq!(left.len(), 1, "{left:?}");
}
