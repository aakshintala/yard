//! What a yardd whose deploy is not confirmed answers and what it refuses
//! (worker.md, section 9a).

use super::*;
use crate::StoreConfig;
use crate::conductor::ConductorError;
use crate::config::Config;
use crate::ports::PortError;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::remote::Connection;
use crate::ports::job_runner::{JobKind, JobRunner, fake::FakeJobRunner, slots};
use crate::store::{Deploy, DeployStep};
use crate::types::Timestamp;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Keeps what it was asked to do outside the store.
#[derive(Default)]
struct Asked {
    /// The times it was asked to write a repo's issues to GitHub.
    issues: AtomicUsize,
    /// What it was asked of the jobs' runner, in order.
    jobs: Mutex<Vec<String>>,
    /// What the next stops of a job answer, in order; one past them is
    /// stopped.
    stops: Mutex<VecDeque<Result<crate::cli::JobStop, ConductorError>>>,
}

impl Lanes for Asked {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<crate::conductor::Report, ConductorError> {
        unreachable!("no pass")
    }
    fn main_ci(&self, _: &str) -> Result<crate::ports::github::BaseCi, ConductorError> {
        unreachable!("no main")
    }
    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption")
    }
    fn sync_issues(&self, _: &str, _: bool, _: &Shared) -> Result<(), ConductorError> {
        self.issues.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        self.jobs.lock().unwrap().push("runner".into());
        Ok(Box::new(FakeJobRunner::new()))
    }
    fn stop_job(&self, _: TicketId, key: &str) -> Result<crate::cli::JobStop, ConductorError> {
        self.jobs.lock().unwrap().push(format!("stop {key}"));
        let answer = self.stops.lock().unwrap().pop_front();
        answer.unwrap_or(Ok(crate::cli::JobStop::Stopped))
    }
}

pub(super) struct World {
    pub(super) server: Server,
    lanes: Arc<Asked>,
    pub(super) store: Store,
    pub(super) deploy: Deploy,
    _dir: crate::testing::TempDir,
}

/// A server on a store whose deploy is at the workers step, unconfirmed.
/// Its config has a worker host, `lane-b`, beside its own.
pub(super) fn world(name: &str) -> World {
    let dir = crate::testing::TempDir::new("deploy", name);
    let text = crate::config::testing::full("yard.db").replacen(
        "\n[service]\n",
        "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
        1,
    ) + "\n[hosts.lane-b]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n";
    let config = Config::parse(&text, dir.path()).unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let store = Store::open(&config.database, clock.clone())
        .unwrap()
        .with_routing(crate::store::testing::team());
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
    let lanes = Arc::new(Asked::default());
    let server = Server {
        config: config.into(),
        clock,
        lanes: lanes.clone(),
        shared: Arc::new(Shared::new(1)),
        request_timeout: Duration::from_secs(1),
        response_timeout: Duration::from_secs(1),
    };
    World {
        server,
        lanes,
        store,
        deploy,
        _dir: dir,
    }
}

impl World {
    /// The runner answers the next stop of a job with `answer`.
    pub(super) fn answer_stop(&self, answer: Result<crate::cli::JobStop, ConductorError>) {
        self.lanes.stops.lock().unwrap().push_back(answer);
    }

    /// What the jobs' runner was asked, in order.
    pub(super) fn asked_jobs(&self) -> Vec<String> {
        self.lanes.jobs.lock().unwrap().clone()
    }

    /// Send `args` as admin.
    pub(super) fn send(&self, args: &[&str]) -> Result<Output, Failure> {
        self.send_as(actor::Actor::Admin, args)
    }

    pub(super) fn send_as(&self, actor: actor::Actor, args: &[&str]) -> Result<Output, Failure> {
        let command = crate::cli::Cli::try_parse_from(["yard", "--config", "c"].iter().chain(args))
            .unwrap()
            .command;
        let request = Request {
            command,
            stdin: "text".into(),
            token: None,
        };
        let caller = Caller {
            actor,
            token: Presented::None,
        };
        match self
            .server
            .respond_as(&request, Ok(caller), None, &mut || false)
        {
            Response::Ok(output) => Ok(output),
            Response::Error(error) => Err(error),
        }
    }
}

#[test]
fn a_command_that_does_more_than_write_the_store_is_refused_and_records_nothing() {
    let world = world("refused");
    let issue = ["token", "issue", "--identity", "worker:lane-host"];
    let audited = world.store.audit_rows().unwrap();
    let refused: [&[&str]; 10] = [
        &issue,
        &["token", "rotate"],
        &["token", "revoke", "--all"],
        &["gh-token", "--repo", "example/widgets"],
        &["run", "t-1"],
        &["adopt", "t-1", "--note", "by hand"],
        &["job", "retool", "1", "--why", "a fix"],
        &["role", "remove", "surveyor"],
        &["lane", "stop", "t-1", "--why", "enough"],
        &["push", "rotate"],
    ];
    // Admin starts no helper job: the owner's token does.
    let owner = actor::Actor::Identity(actor::OWNER_IDENTITY.into());
    let helper: &[&str] = &["job", "run", "--model", "model-a", "--prompt-file", "-"];
    let answers = refused
        .map(|args| (args, world.send(args)))
        .into_iter()
        .chain([(helper, world.send_as(owner, helper))]);
    for (args, answer) in answers {
        let error = answer.unwrap_err();
        assert!(
            error.contains(&world.deploy.name()) && error.contains("nothing was done"),
            "{args:?}: {error}"
        );
        assert_eq!(error.code, Some(FailureCode::Deploying), "{args:?}");
    }
    assert_eq!(world.store.audit_rows().unwrap(), audited);
    assert!(world.store.live_tokens().unwrap().is_empty());
    // Any other refusal has no code, during a deploy too.
    let real = world.send(&["ticket", "show", "t-999"]).unwrap_err();
    assert_eq!(real.code, None, "{real}");

    world.store.confirm_deploy(world.deploy.id).unwrap();
    world.send(&issue).unwrap();
    assert_eq!(world.store.live_tokens().unwrap().len(), 1);
}

/// A command that stops a job, reads a job's result, restarts the workers or
/// removes a build cache asks nothing of a runner or a worker and changes no
/// record until the deploy is confirmed; then each does its work.
#[test]
fn a_command_that_orders_a_runner_or_a_worker_waits_for_the_confirmation() {
    let world = world("orders");
    let store = &world.store;
    let helper = store.new_caller_helper("flywheel", "model-a").unwrap();
    let ticket = crate::store::testing::ticket(store, "one", &[]).id;
    let run = store.start_run(ticket, "test-host").unwrap();
    store.new_job(run, ticket, JobKind::Build).unwrap();
    let key = store.unfinished_jobs(ticket).unwrap()[0].key.clone();
    let cache = slots::cache_of(
        &world.server.config.get().worktrees,
        Path::new("example/widgets"),
    );
    std::fs::create_dir_all(&cache).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let mut far = BufReader::new(listener.accept().unwrap().0);
    let connection = Arc::new(Connection::new("lane-b", near));
    assert!(world.server.shared.workers.insert(connection));

    let (helper_id, ticket_id) = (helper.id.0.to_string(), ticket.to_string());
    let kill: &[&str] = &["job", "kill", &helper_id];
    let wait: &[&str] = &["job", "wait", &helper_id];
    let stop: &[&str] = &["job", "stop", &ticket_id, "--why", "enough"];
    let restart: &[&str] = &["restart", "workers"];
    let clear: &[&str] = &["cache", "clear", "--repo", "example/widgets"];
    let clear_far: &[&str] = &[
        "cache",
        "clear",
        "--repo",
        "example/widgets",
        "--host",
        "lane-b",
    ];
    let events = store.events(ticket).unwrap();
    let posts = store.posts_after(0).unwrap();
    for args in [kill, wait, stop, restart, clear, clear_far] {
        let error = world.send(args).unwrap_err();
        assert!(
            error.contains(&world.deploy.name()) && error.contains("nothing was done"),
            "{args:?}: {error}"
        );
        assert_eq!(error.code, Some(FailureCode::Deploying), "{args:?}");
    }
    assert!(world.lanes.jobs.lock().unwrap().is_empty());
    assert_eq!(store.helper(helper.id).unwrap().state, None);
    assert_eq!(store.unfinished_jobs(ticket).unwrap().len(), 1);
    assert_eq!(store.events(ticket).unwrap(), events);
    assert_eq!(store.posts_after(0).unwrap(), posts);
    assert!(cache.exists());
    let mut line = String::new();
    far.get_ref().set_nonblocking(true).unwrap();
    let nothing = far.read_line(&mut line).unwrap_err();
    assert_eq!(nothing.kind(), ErrorKind::WouldBlock, "{line}");
    far.get_ref().set_nonblocking(false).unwrap();

    store.confirm_deploy(world.deploy.id).unwrap();
    world.send(kill).unwrap();
    assert!(store.helper(helper.id).unwrap().state.is_some());
    world.send(wait).unwrap();
    world.send(stop).unwrap();
    let asked = world.lanes.jobs.lock().unwrap().clone();
    assert_eq!(asked, ["runner", "runner", &format!("stop {key}")]);
    let stopped = store.events(ticket).unwrap();
    assert!(stopped.iter().any(|event| event.name == "job.stopped"));
    world.send(clear).unwrap();
    assert!(!cache.exists());
    world.send(restart).unwrap();
    far.read_line(&mut line).unwrap();
    assert_eq!(line, "{\"type\":\"restart\"}\n");
    assert!(store.posts_after(0).unwrap().len() > posts.len());
}

#[test]
fn reads_work_and_writes_wait_until_the_deploy_is_kept() {
    let world = world("answers");
    world.send(&["token", "list"]).unwrap();
    world.send(&["ticket", "list"]).unwrap();
    let post = [
        "post", "--from", "surveyor", "--ask", "flywheel", "--kind", "post", "--text", "hello",
    ];
    assert_eq!(
        world.send(&post).unwrap_err().code,
        Some(FailureCode::Deploying)
    );
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "one",
        "--summary",
        "Adds one.",
        "--as-is",
        "--body-file",
        "-",
    ];
    assert_eq!(
        world.send(&new).unwrap_err().code,
        Some(FailureCode::Deploying)
    );
    assert!(world.store.list_tickets().unwrap().is_empty());
    assert_eq!(world.lanes.issues.load(Ordering::SeqCst), 0);

    world.store.confirm_deploy(world.deploy.id).unwrap();
    world.send(&post).unwrap();
    world.send(&new).unwrap();
    assert_eq!(world.lanes.issues.load(Ordering::SeqCst), 1);
}

#[test]
fn reads_answer_without_token_pickup_lookup_or_seen_marks_and_stop_still_works() {
    let world = world("read-marks");
    let config = world.server.config.get();
    let connection = Store::open_configured(&config, world.server.clock.clone()).unwrap();
    let (store, activation) = crate::store::testing::as_running_activation(connection, "surveyor");
    store.restore_seen(activation, Some(0)).unwrap();
    let token = "yard_role_readsduringdeploy";
    store
        .issue_activation_token_for(
            activation,
            "surveyor",
            &actor::hash(token),
            Timestamp(i64::MAX),
            None,
        )
        .unwrap();
    let post = store
        .new_post(&crate::store::NewPost {
            sender: "flywheel".into(),
            addressee: Some("surveyor".into()),
            kind: crate::store::PostKind::Post,
            ticket: None,
            reply_to: None,
            body: "keep these words".into(),
        })
        .unwrap();
    let read = |words: &[&str]| {
        let command = crate::cli::Cli::try_parse_from(
            ["yard", "--config", "c"]
                .into_iter()
                .chain(words.iter().copied()),
        )
        .unwrap()
        .command;
        world.server.respond(
            &Request {
                command,
                stdin: String::new(),
                token: Some(token.into()),
            },
            actor::own_uid() + 1,
            &mut || false,
        )
    };
    let before = crate::store::testing::dump(&store);
    for words in [
        &["ticket", "list"][..],
        &["deploy", "status"],
        &["read", "--id", &post.id.to_string()],
        &["read", "--decisions", "--for", "surveyor"],
        &[
            "wait",
            "--for",
            "surveyor",
            "--after",
            "0",
            "--timeout",
            "0",
        ],
        &["query", "SELECT id FROM tickets"],
        &["search", "keep"],
        &["role", "mark", "--role", "surveyor"],
        &["role", "mark", "--list"],
        &["find", "--uses"],
    ] {
        let response = read(words);
        assert!(
            matches!(response, Response::Ok(_)),
            "{words:?}: {response:?}"
        );
        assert_eq!(
            crate::store::testing::dump(&store),
            before,
            "{words:?} marked the read"
        );
    }
    world.send(&["token", "list"]).unwrap();
    assert_eq!(crate::store::testing::dump(&store), before);
    for words in [
        &["token", "list"][..],
        &["ticket", "show", "999999"],
        &["query", "SELECT absent FROM tickets"],
    ] {
        let response = read(words);
        let Response::Error(error) = response else {
            panic!("{words:?} should fail")
        };
        assert_ne!(
            error.code,
            Some(FailureCode::Deploying),
            "{words:?}: {error}"
        );
        assert_eq!(
            crate::store::testing::dump(&store),
            before,
            "{words:?} recorded its refusal"
        );
    }
    store.confirm_deploy(world.deploy.id).unwrap();
    assert!(matches!(
        read(&["ticket", "show", "999999"]),
        Response::Error(_)
    ));
    let refusals: i64 = rusqlite::Connection::open(&config.database)
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM refusals WHERE activation = ?1",
            [activation],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        refusals, 1,
        "a failed read after keep still records its refusal"
    );
    assert!(matches!(
        read(&["read", "--decisions", "--for", "surveyor"]),
        Response::Ok(_)
    ));
    assert!(store.seen_at_of(activation).unwrap() > 0);
    assert!(matches!(
        read(&["read", "--id", &post.id.to_string()]),
        Response::Ok(_)
    ));
    assert_eq!(store.pickups_of(&[post.id]).unwrap()[&post.id].len(), 1);

    let stopped = self::world("deploy-stop");
    stopped.store.tell_deploy(stopped.deploy.id).unwrap();
    stopped.send(&["deploy", "status"]).unwrap();
    stopped.send(&["deploy", "stop"]).unwrap();
    assert!(stopped.store.unconfirmed_deploy().unwrap().is_none());
}
