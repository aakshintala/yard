//! `yard deploy start`, `status` and `stop` through the server: what each
//! refuses, and what it does (worker.md, section 9a). The whole run of a
//! deploy is tested in `worker::tests::deploys`. `rollback` is in its own file.

use super::*;
use crate::conductor::ConductorError;
use crate::config::{Config, HostKind, own_os};
use crate::ports::PortError;
use crate::ports::clock::fake::FakeClock;
use crate::ports::git::fake::FakeGit;
use crate::ports::github::{CommitCi, fake::FakeCodeHost};
use crate::ports::job_runner::JobKind;
use crate::ports::job_runner::remote::Connection;
use crate::service::MovePorts;
use crate::store::{Caps, DeployStep, NewToken, REVIEW_WORKER, Revoke};
use crate::types::{CommitSha, Timestamp};
use crate::update_helper::Helper;
use crate::worker::protocol::Message;
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

mod rollback;

/// Main's newest commit, whose CI has not finished.
const HEAD: &str = "3333333333333333333333333333333333333333";
const GREEN: &str = "2222222222222222222222222222222222222222";
/// The build yardd runs.
const RUNNING: &str = "1111111111111111111111111111111111111111";
const OLDER: &str = "0000000000000000000000000000000000000000";
const CAPS: Caps = Caps {
    lanes: 2,
    builds: 1,
};

/// GitHub with a main of four commits, and a git that finds `differ` changed.
#[derive(Default)]
struct Repo {
    differ: Mutex<Vec<String>>,
    /// The two commits last compared, and the paths.
    compared: Mutex<Vec<String>>,
    /// Whether no Mac has passed [`GREEN`].
    no_mac_pass: AtomicBool,
}

impl Lanes for Repo {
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
        unreachable!("no issues")
    }
    fn activation_jobs(&self) -> Result<Box<dyn crate::ports::job_runner::JobRunner>, PortError> {
        unreachable!("no jobs")
    }
    fn public_yard_releases(&self) -> Result<Vec<String>, ConductorError> {
        Ok(vec![GREEN.to_string(), RUNNING.to_string()])
    }
    fn public_yard_mac_tested(&self, _: &str) -> Result<bool, ConductorError> {
        Ok(!self.no_mac_pass.load(Ordering::Relaxed))
    }
    fn public_yard_paths_changed(
        &self,
        from: &str,
        to: &str,
        paths: &[&str],
    ) -> Result<Vec<String>, ConductorError> {
        self.paths_between(crate::config::YARD_REPO, from, to, paths)
    }
    fn move_ports(&self, _: &str) -> Result<MovePorts, ConductorError> {
        let github = FakeCodeHost::new();
        let ended = CommitCi::Ended("failure".to_string());
        github.set_history(vec![
            (CommitSha(HEAD.into()), CommitCi::Running("queued".into())),
            (CommitSha(GREEN.into()), CommitCi::Green),
            (CommitSha(RUNNING.into()), CommitCi::Green),
            (CommitSha(OLDER.into()), ended),
        ]);
        if self.no_mac_pass.load(Ordering::Relaxed) {
            github.set_check_unpassed(GREEN, "check-macos");
        }
        Ok((Box::new(FakeGit::new()), Box::new(github)))
    }
    fn paths_between(
        &self,
        repo: &str,
        from: &str,
        to: &str,
        paths: &[&str],
    ) -> Result<Vec<String>, ConductorError> {
        let mut compared = vec![repo.to_string(), from.to_string(), to.to_string()];
        compared.extend(paths.iter().map(|path| path.to_string()));
        *self.compared.lock().unwrap() = compared;
        Ok(self.differ.lock().unwrap().clone())
    }
}

struct World {
    server: Server,
    repo: Arc<Repo>,
    store: Store,
    clock: Arc<FakeClock>,
    /// The far ends of the workers' links.
    links: Vec<TcpStream>,
    dir: crate::testing::TempDir,
}

/// A server of build [`RUNNING`] with no deploy, its own host and one worker
/// host, `lane-b`, which is connected.
fn world(name: &str) -> World {
    let mut world = unconnected(name);
    world.connect("lane-b");
    world
}

fn unconnected(name: &str) -> World {
    serving(name, "")
}

/// [`unconnected`], with `more` at the end of the config.
fn serving(name: &str, more: &str) -> World {
    let dir = crate::testing::TempDir::new("deploy-start", name);
    let text = crate::config::testing::full("yard.db").replacen(
        "\n[service]\n",
        "\n[service]\nworker_listen = \"127.0.0.1:0\"\n",
        1,
    ) + "\n[hosts.lane-b]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n"
        + more;
    let mut config = Config::parse(&text, dir.path()).unwrap();
    config.service.own_repo = Some("example/widgets".to_string());
    let clock = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    for host in config.hosts.keys() {
        store.set_caps(host, CAPS).unwrap();
        store.set_job_cap(host, 3).unwrap();
    }
    let repo = Arc::new(Repo::default());
    let shared = Shared::new(1);
    let helper = Helper {
        dir: dir.path().to_path_buf(),
        ..Helper::default()
    };
    shared.helpers.set(helper, &RUNNING[..12], "ghs_x");
    let server = Server {
        config: config.into(),
        clock: clock.clone(),
        lanes: repo.clone(),
        shared: Arc::new(shared),
        request_timeout: Duration::from_secs(1),
        response_timeout: Duration::from_secs(1),
    };
    World {
        server,
        repo,
        store,
        clock,
        links: Vec::new(),
        dir,
    }
}

impl World {
    /// Serve `example/gears` too, with `[service] own_repo` as `own`.
    fn serve_two(&mut self, own: Option<&str>) {
        let mut config = (*self.server.config.get()).clone();
        let second = config.repos["example/widgets"].clone();
        config.repos.insert("example/gears".to_string(), second);
        config.service.own_repo = own.map(str::to_string);
        self.server.config = config.into();
    }

    /// Take `[github]` and every repo out, as a new install has it.
    fn disconnect(&mut self) {
        let mut config = (*self.server.config.get()).clone();
        config.github = None;
        config.repos.clear();
        config.service.own_repo = None;
        self.server.config = config.into();
    }

    fn connect(&mut self, host: &str) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        self.links.push(listener.accept().unwrap().0);
        let connection = Arc::new(Connection::new(host, near));
        assert!(self.server.shared.workers.insert(connection));
    }

    fn deploy_as(&self, actor: actor::Actor, args: &[&str]) -> Result<Output, Failure> {
        let words = ["yard", "--config", "c", "deploy"];
        let command = crate::cli::Cli::try_parse_from(words.iter().chain(args))
            .unwrap()
            .command;
        let request = Request {
            command,
            stdin: String::new(),
            token: None,
        };
        let caller = Caller {
            actor,
            token: Presented::None,
        };
        let answer = self
            .server
            .respond_as(&request, Ok(caller), None, &mut || false);
        match answer {
            Response::Ok(output) => Ok(output),
            Response::Error(error) => Err(error),
        }
    }

    fn deploy(&self, args: &[&str]) -> Result<Output, Failure> {
        self.deploy_as(actor::Actor::Admin, args)
    }

    /// `args` is refused in words that hold each of `said`, and no deploy is
    /// recorded.
    fn refuses(&self, args: &[&str], said: &[&str]) {
        let error = self.deploy(args).unwrap_err();
        for said in said {
            assert!(error.contains(said), "{args:?}: {said}: {error}");
        }
        assert!(self.store.newest_deploy().unwrap().is_none(), "{args:?}");
    }

    fn posts(&self) -> Vec<String> {
        let posts = self.store.posts_after(0).unwrap();
        posts.into_iter().map(|post| post.body).collect()
    }
}

#[test]
fn start_records_a_deploy_of_the_newest_green_commit() {
    let world = world("starts");
    let started = world.deploy(&["start"]).unwrap();
    assert_eq!(started.value["sha"], GREEN);
    assert_eq!(started.value["rollback_from"], serde_json::Value::Null);
    let deploy = world.store.deploy().unwrap().unwrap();
    assert_eq!(started.value["deploy"], deploy.name());
    assert_eq!(deploy.commit, GREEN);
    assert_eq!(deploy.step, DeployStep::Fetch);
    assert!(deploy.without.is_empty());
    let compared = world.repo.compared.lock().unwrap().clone();
    let by_hand = [
        "example/widgets",
        &RUNNING[..12],
        GREEN,
        "yard/deploy/systemd",
        "yard/deploy/launchd",
        "yard/deploy/yard-update.py",
        "yard/deploy/install-update-helper.sh",
    ];
    assert_eq!(compared, by_hand);

    // A second one is refused while it runs.
    let error = world.deploy(&["start"]).unwrap_err();
    for said in [deploy.name().as_str(), "already runs", GREEN] {
        assert!(error.contains(said), "{said}: {error}");
    }
    assert_eq!(world.store.deploy().unwrap().unwrap().id, deploy.id);
}

#[test]
fn start_refuses_changed_units_unless_the_hand_step_is_done() {
    let world = world("units");
    let unit = "yard/deploy/systemd/yardd.service";
    *world.repo.differ.lock().unwrap() = vec![unit.to_string()];
    world.refuses(&["start"], &[unit, "INSTALL.md", "--units-by-hand"]);
    world.deploy(&["start", GREEN, "--units-by-hand"]).unwrap();
    assert_eq!(world.store.deploy().unwrap().unwrap().commit, GREEN);
}

/// A token of the review worker's, as the store holds it.
fn review_token(store: &Store) {
    let issued = NewToken {
        identity: REVIEW_WORKER.into(),
        hash: "hash".into(),
        scope: serde_json::json!({"review": true}),
        bind_uid: None,
        ticket: None,
        claim_gen: None,
        expires_at: None,
    };
    store.issue_token(&issued, "admin").unwrap();
}

#[test]
fn a_review_worker_is_a_deploys_host_only_with_trust_on_and_a_live_token() {
    // A token with trust off, a record it wrote, a revoked token: none counts.
    let token = world("review-token");
    review_token(&token.store);
    let record = world("review-record");
    let ticket = crate::store::testing::ticket(&record.store, "one", &[]).id;
    let payload = serde_json::json!({"by": REVIEW_WORKER}).to_string();
    let conn = rusqlite::Connection::open(record.dir.path().join("yard.db")).unwrap();
    conn.execute(
        "INSERT INTO events (ticket_id, name, payload, at) VALUES (?1, 'review.done', ?2, 1)",
        rusqlite::params![ticket.0, payload],
    )
    .unwrap();
    let revoked = world("review-revoked");
    revoked.store.trust_reviews("admin").unwrap();
    review_token(&revoked.store);
    let which = Revoke::Identity(REVIEW_WORKER);
    revoked.store.revoke_tokens(&which, "admin").unwrap();
    for world in [token, record, revoked] {
        let said = ["not one of the deploy's hosts", "review trust"];
        world.refuses(&["start", "--without", REVIEW_WORKER], &said);
        world.deploy(&["start"]).unwrap();
        let status = world.deploy(&["status"]).unwrap();
        assert!(status.value["hosts"].get(REVIEW_WORKER).is_none());
    }
}

#[test]
fn start_refuses_a_review_worker_that_is_down_unless_it_is_left_out() {
    let mut up = world("review-up");
    let mut down = world("review-down");
    for world in [&up, &down] {
        world.store.trust_reviews("admin").unwrap();
        review_token(&world.store);
    }
    let said = ["worker:review is not connected", "--without worker:review"];
    down.refuses(&["start"], &said);
    // Leaving out a lane host does not leave out the review worker.
    down.refuses(&["start", "--without", "lane-b"], &said);
    let status = down.deploy(&["status"]).unwrap();
    assert_eq!(status.value["hosts"][REVIEW_WORKER], "not connected");
    let started = down.deploy(&["start", "--without", REVIEW_WORKER]).unwrap();
    assert_eq!(started.value["without"], serde_json::json!([REVIEW_WORKER]));
    down.links.clear();

    up.connect(REVIEW_WORKER);
    let status = up.deploy(&["status"]).unwrap();
    assert_eq!(status.value["hosts"][REVIEW_WORKER], RUNNING[..12]);
    let line = format!("worker:review: build {}", &RUNNING[..12]);
    assert!(status.text.contains(&line), "{}", status.text);
    up.deploy(&["start"]).unwrap();
}

#[test]
fn a_drain_waits_for_the_review_workers_job_of_a_lane_host_left_out() {
    let mut world = unconnected("review-job");
    world.store.trust_reviews("admin").unwrap();
    review_token(&world.store);
    world.connect(REVIEW_WORKER);
    world.deploy(&["start", "--without", "lane-b"]).unwrap();
    let deploy = world.store.deploy().unwrap().unwrap();
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let run = world.store.start_run(ticket, "lane-b").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.store.set_job_handle(job.id, "1").unwrap();
    let conn = rusqlite::Connection::open(world.dir.path().join("yard.db")).unwrap();
    conn.execute(
        "UPDATE jobs SET review_nonce = 'n', review_head = 'h' WHERE id = ?1",
        [job.id.0],
    )
    .unwrap();
    let own = world.server.config.get().service.host.clone();
    assert!(world.store.begin_drain(deploy.id, &[(own, CAPS)]).unwrap());
    let status = world.deploy(&["status"]).unwrap();
    let waits = status.value["waits_on"].to_string();
    assert!(waits.contains(&format!("{ticket} on lane-b")), "{waits}");
}

#[test]
fn start_refuses_a_host_it_cannot_leave_out_or_reach() {
    let up = world("hosts");
    let own = up.server.config.get().service.host.clone();
    up.refuses(&["start", "--without", "elsewhere"], &["not in yardd's"]);
    up.refuses(&["start", "--without", &own], &["yardd's own host"]);

    let down = unconnected("hosts-down");
    let said = ["lane-b is not connected", "--without lane-b"];
    down.refuses(&["start"], &said);
    let started = down.deploy(&["start", "--without", "lane-b"]).unwrap();
    assert_eq!(started.value["without"], serde_json::json!(["lane-b"]));
    assert_eq!(down.store.deploy().unwrap().unwrap().without, ["lane-b"]);
}

/// `lane-b` is a Mac: a commit goes on it only once `check-macos` passed
/// there, and a deploy that leaves it out does not wait. On a Mac yardd's own
/// host is one too, and cannot be left out.
#[test]
fn start_puts_on_a_mac_only_a_commit_a_mac_has_tested() {
    let mut world = unconnected("mac-tested");
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let near = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    world.links.push(listener.accept().unwrap().0);
    let mac = Arc::new(Connection::new("lane-b", near));
    mac.receive(Message::Capacity {
        lanes: Some(1),
        builds: Some(1),
        jobs: None,
        repos: vec!["example/widgets".to_string()],
        only_marked: false,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: Some("mac".to_string()),
        split: false,
    });
    assert!(world.server.shared.workers.insert(mac));
    world.repo.no_mac_pass.store(true, Ordering::Relaxed);
    let gh = "gh workflow run yard-macos.yml --repo example/widgets --ref main";
    if HostKind::of(own_os()) == Some(HostKind::Mac) {
        let said = [
            "check-macos has not passed",
            "does not go on lane-b, lane-host",
            gh,
        ];
        world.refuses(&["start"], &said);
        world.refuses(&["start", GREEN], &said);
        let error = world.deploy(&["start"]).unwrap_err();
        assert!(!error.contains("--without"), "{error}");
        // Leaving out lane-b leaves yardd's own Mac, which has not passed.
        let error = world.deploy(&["start", "--without", "lane-b"]).unwrap_err();
        assert!(error.contains("does not go on lane-host"), "{error}");
        assert!(!error.contains("lane-b"), "{error}");
        assert!(world.store.newest_deploy().unwrap().is_none());
    } else {
        let said = [
            "check-macos has not passed",
            "does not go on lane-b",
            gh,
            "--without lane-b",
        ];
        world.refuses(&["start"], &said);
        world.refuses(&["start", GREEN], &said);
        world.deploy(&["start", "--without", "lane-b"]).unwrap();
        let first = world.store.deploy().unwrap().unwrap();
        assert!(world.store.end_deploy(first.id, "stopped").unwrap());
    }

    world.repo.no_mac_pass.store(false, Ordering::Relaxed);
    let started = world.deploy(&["start"]).unwrap();
    assert_eq!(started.value["without"], serde_json::json!([]));
}

#[test]
fn start_and_pick_public_releases_without_github_or_a_served_repo() {
    let mut world = world("no-github");
    world.disconnect();
    assert_eq!(world.deploy(&["pick"]).unwrap().value["sha"], GREEN);
    let refused = world.deploy(&["start", HEAD]).unwrap_err();
    assert!(refused.contains("no unique published release"), "{refused}");
    assert_eq!(world.deploy(&["start"]).unwrap().value["sha"], GREEN);
    assert_eq!(world.store.deploy().unwrap().unwrap().own_repo, None);
    assert_eq!(
        world.repo.compared.lock().unwrap()[0],
        crate::config::YARD_REPO
    );
}

#[test]
fn start_uses_public_releases_when_several_repos_have_no_own_repo() {
    let mut world = world("repos");
    world.serve_two(None);
    assert_eq!(world.deploy(&["pick"]).unwrap().value["sha"], GREEN);
    assert_eq!(world.deploy(&["start"]).unwrap().value["sha"], GREEN);
    assert_eq!(world.store.deploy().unwrap().unwrap().own_repo, None);
}

#[test]
fn a_different_single_repo_uses_releases_but_the_canonical_single_repo_uses_ci() {
    let mut world = world("single-repo-source");
    let mut config = (*world.server.config.get()).clone();
    config.service.own_repo = None;
    world.server.config = config.clone().into();
    assert_eq!(
        world.deploy(&["pick"]).unwrap().value["repo"],
        crate::config::YARD_REPO
    );
    let served = config.repos.remove("example/widgets").unwrap();
    config
        .repos
        .insert(crate::config::YARD_REPO.to_string(), served);
    world.server.config = config.into();
    assert_eq!(
        world.deploy(&["pick"]).unwrap().value["repo"],
        crate::config::YARD_REPO
    );
    world.deploy(&["start"]).unwrap();
    assert_eq!(
        world.store.deploy().unwrap().unwrap().own_repo.as_deref(),
        Some(crate::config::YARD_REPO)
    );
}

#[test]
fn start_runs_with_yards_own_repo_named_and_another_served() {
    let mut world = unconnected("own-repo");
    let text = crate::config::testing::full("yard.db").replacen(
        "\n[service]\n",
        "\n[service]\nworker_listen = \"127.0.0.1:0\"\nown_repo = \"example/gears\"\n",
        1,
    ) + "\n[hosts.lane-b]\nlanes = 1\nbuilds = 1\nworker_token = \"token\"\n\
         \n[repos.\"example/gears\"]\nbase_branch = \"main\"\nrole = \"flywheel\"\ncheck = \"true\"\n";
    let config = Config::parse(&text, world.dir.path()).expect("the config names yard's own repo");
    world.server.config = config.into();
    world.connect("lane-b");
    world.deploy(&["start"]).unwrap();
    assert_eq!(world.repo.compared.lock().unwrap()[0], "example/gears");
}

#[test]
fn start_of_a_named_commit_runs_with_two_repos_served() {
    let mut world = world("own-repo-sha");
    world.serve_two(Some("example/gears"));
    let started = world.deploy(&["start", GREEN]).unwrap();
    assert_eq!(started.value["sha"], GREEN);
    assert_eq!(world.repo.compared.lock().unwrap()[0], "example/gears");
}

#[test]
fn pick_reads_yards_own_repo_and_a_named_one_wins() {
    let mut world = world("own-repo-pick");
    world.serve_two(Some("example/gears"));
    let picked = world.deploy(&["pick"]).unwrap();
    assert_eq!(picked.value["sha"], GREEN);
    let config = world.server.config.get();
    let repo_of = crate::service::deploy_pick::repo_of;
    assert_eq!(repo_of(&config, None).unwrap(), "example/gears");
    let named = repo_of(&config, Some("example/widgets")).unwrap();
    assert_eq!(named, "example/widgets");
}

#[test]
fn a_config_whose_own_repo_is_not_served_is_refused() {
    let text = crate::config::testing::full("yard.db").replacen(
        "\n[service]\n",
        "\n[service]\nown_repo = \"example/gears\"\n",
        1,
    );
    let dir = crate::testing::TempDir::new("deploy-start", "own-repo-unserved");
    let error = Config::parse(&text, dir.path()).unwrap_err().to_string();
    for said in ["[service] own_repo", "example/gears", "[repos]"] {
        assert!(error.contains(said), "{said}: {error}");
    }
}

/// A lane host left out of a kept deploy is ordered the build before, whose
/// fallback fetches from yard's own repo.
#[test]
fn a_lane_hosts_order_carries_a_token_for_yards_own_repo() {
    let mut world = unconnected("own-repo-order");
    let left = ["lane-b".to_string()];
    let deploy = world
        .store
        .begin_deploy_without(RUNNING, &left, &left, None)
        .unwrap()
        .unwrap();
    let conn = rusqlite::Connection::open(world.dir.path().join("yard.db")).unwrap();
    conn.execute("UPDATE deploys SET step = 'workers'", [])
        .unwrap();
    assert!(world.store.confirm_deploy(deploy.id).unwrap());
    assert!(world.store.end_deploy(deploy.id, "done").unwrap());
    let order = |world: &World| {
        let config = world.server.config.get();
        let tokens = crate::ports::github::live::TokenCache::default();
        let helpers = &world.server.shared.helpers;
        let (order, _) = helpers.refusing(&config, &world.store, &tokens, "lane-b", None);
        order.expect("an order for the host left out")
    };

    world.serve_two(None);
    assert!(order(&world).token.is_none());
    world.serve_two(Some("example/gears"));
    assert!(order(&world).token.is_some());
    let asked = world.server.shared.helpers.asked_for();
    assert_eq!(asked.as_deref(), Some("example/gears"));
}

/// `[service] own_repo` changes or goes while a deploy runs, and yardd starts
/// again. The deploy is a rollback at its workers step, whose order to a host
/// that connects carries a token.
#[test]
fn a_running_deploy_keeps_the_own_repo_it_started_with() {
    let mut world = world("own-repo-kept");
    world.serve_two(Some("example/gears"));
    world.deploy(&["start"]).unwrap();
    let started = world.store.deploy().unwrap().unwrap();
    assert_eq!(started.own_repo.as_deref(), Some("example/gears"));
    assert!(world.store.end_deploy(started.id, "stopped").unwrap());

    let hosts = ["lane-b".to_string()];
    let own = world.server.config.get().own_repo().map(str::to_string);
    let deploy = world
        .store
        .begin_rollback(RUNNING, &hosts, &[], own.as_deref())
        .unwrap()
        .unwrap();
    world
        .store
        .deploy_step(deploy.id, DeployStep::Workers)
        .unwrap();
    let helper = world.server.shared.helpers.own();
    let answer = serde_json::json!({
        "id": format!("{}-1", deploy.name()), "action": "previous", "commit": RUNNING,
        "outcome": "installed", "reason": null, "running": RUNNING, "from": null, "to": null,
    });
    std::fs::write(helper.result_file(), answer.to_string()).unwrap();
    let tokens = crate::ports::github::live::TokenCache::default();
    for now in [Some("example/widgets"), None] {
        world.serve_two(now);
        // A yardd that starts now remembers nothing of the deploy.
        let helpers = crate::service::deploy::Helpers::default();
        helpers.set(helper.clone(), &RUNNING[..12], "ghs_x");
        let config = world.server.config.get();
        let (order, _) = helpers.refusing(&config, &world.store, &tokens, "lane-b", None);
        assert!(order.expect("an order").token.is_some(), "{now:?}");
        assert_eq!(helpers.asked_for().as_deref(), Some("example/gears"));
    }
    // The next deploy takes the config's.
    assert!(world.store.end_deploy(deploy.id, "stopped").unwrap());
    world.serve_two(Some("example/widgets"));
    world.deploy(&["start"]).unwrap();
    let next = world.store.deploy().unwrap().unwrap();
    assert_eq!(next.own_repo.as_deref(), Some("example/widgets"));
}

/// The drain's zero caps hold until the deploy ends: a raised one would start
/// a job or a check that the restart then cuts off.
#[test]
fn caps_are_not_raised_on_a_drained_host() {
    let world = world("drain-caps");
    world.deploy(&["start"]).unwrap();
    let deploy = world.store.deploy().unwrap().unwrap();
    let hosts: Vec<(String, Caps)> = world
        .server
        .config
        .get()
        .hosts
        .keys()
        .map(|host| (host.clone(), CAPS))
        .collect();
    assert!(world.store.begin_drain(deploy.id, &hosts).unwrap());
    let caps = |args: &[&str]| {
        let words = ["yard", "--config", "c", "caps", "--host", "lane-b"];
        let cli = crate::cli::Cli::try_parse_from(words.iter().chain(args)).unwrap();
        world.server.caps_command(&cli.command)
    };
    for args in [["--builds", "1"], ["--jobs", "1"]] {
        let error = caps(&args).unwrap_err();
        assert!(
            matches!(error, CliError::Deploying(_)),
            "{args:?}: {error:?}"
        );
        assert_eq!(world.store.job_cap("lane-b").unwrap(), Some(0), "{args:?}");
        let builds = world.store.caps("lane-b").unwrap().unwrap().builds;
        assert_eq!(builds, 0, "{args:?}");
    }
    // Lowering a cap, or setting the lanes the drain leaves, opens nothing.
    caps(&["--builds", "0", "--jobs", "0", "--lanes", "2"]).unwrap();
}

#[test]
fn start_refuses_a_commit_that_is_short_not_green_or_running() {
    let world = world("commits");
    world.refuses(&["start", &GREEN[..12]], &["40 hex characters"]);
    let not_green = ["not finished", "the last green commit is", GREEN];
    world.refuses(&["start", HEAD], &not_green);
    world.refuses(&["start", OLDER], &["ended failure", GREEN]);
    world.refuses(&["start", RUNNING], &["yardd already runs", RUNNING]);
}

#[test]
fn stop_ends_a_deploy_before_any_host_changes_build_and_tells_the_chief() {
    let world = world("stops");
    let config = world.server.config.get();
    let deploy = {
        world.deploy(&["start"]).unwrap();
        world.store.deploy().unwrap().unwrap()
    };
    let hosts: Vec<(String, Caps)> = config
        .hosts
        .keys()
        .map(|host| (host.clone(), CAPS))
        .collect();
    assert!(world.store.begin_drain(deploy.id, &hosts).unwrap());
    let none = Caps {
        lanes: 0,
        builds: 0,
    };
    assert_ne!(world.store.caps("lane-b").unwrap(), Some(CAPS));
    assert_eq!(
        world.store.caps("lane-b").unwrap().unwrap().builds,
        none.builds
    );

    let stopped = world.deploy(&["stop"]).unwrap();
    assert_eq!(stopped.value["deploy"], deploy.name());
    let (_, outcome) = world.store.newest_deploy().unwrap().unwrap();
    assert_eq!(outcome.as_deref(), Some("stopped"));
    for host in config.hosts.keys() {
        assert_eq!(world.store.caps(host).unwrap(), Some(CAPS), "{host}");
        assert_eq!(world.store.job_cap(host).unwrap(), Some(3), "{host}");
    }
    let own = world.server.shared.slots(&config.service.host);
    assert_eq!(own.cap(), CAPS.builds);
    assert!(!own.job_cap_is_zero());
    let posts = world.posts();
    assert_eq!(posts.len(), 1, "{posts:?}");
    let said = format!("{} was stopped by admin", deploy.name());
    assert!(posts[0].contains(&said), "{}", posts[0]);
}

#[test]
fn stop_refuses_with_no_deploy_once_builds_change_and_once_it_is_kept() {
    let world = world("stop-refused");
    let refuses = |said: &str| {
        let error = world.deploy(&["stop"]).unwrap_err();
        assert!(error.contains(said), "{said}: {error}");
    };
    refuses("no deploy runs");
    world.deploy(&["start"]).unwrap();
    let id = world.store.deploy().unwrap().unwrap().id;
    for step in [DeployStep::Yardd, DeployStep::Workers] {
        world.store.deploy_step(id, step).unwrap();
        refuses("is changing the hosts' build");
    }
    world.store.confirm_deploy(id).unwrap();
    refuses("which is kept");
    assert!(world.store.deploy().unwrap().is_some());
    assert!(world.posts().is_empty());
}

#[test]
fn status_says_the_step_what_it_waits_on_and_each_hosts_build() {
    let world = world("status");
    let own = world.server.config.get().service.host.clone();
    let status = || world.deploy(&["status"]).unwrap();
    let none = status();
    assert!(none.text.starts_with("no deploy yet"), "{}", none.text);
    assert_eq!(none.value["hosts"]["lane-b"], RUNNING[..12]);

    world.deploy(&["start"]).unwrap();
    let deploy = world.store.deploy().unwrap().unwrap();
    let fetch = status();
    assert_eq!(fetch.value["step"], "fetch");
    let waits = fetch.value["waits_on"].to_string();
    assert!(waits.contains(&own) && waits.contains("lane-b"), "{waits}");

    // The drain names each job that runs, and how long it still has.
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let run = world.store.start_run(ticket, "lane-b").unwrap();
    let job = world.store.new_job(run, ticket, JobKind::Build).unwrap();
    world.store.set_job_handle(job.id, "1").unwrap();
    let hosts = [(own.clone(), CAPS), ("lane-b".to_string(), CAPS)];
    assert!(world.store.begin_drain(deploy.id, &hosts).unwrap());
    world.clock.advance(Duration::from_secs(5 * 60));
    let drain = status();
    assert_eq!(drain.value["step"], "drain");
    let waits = drain.value["waits_on"].to_string();
    assert!(waits.contains(&format!("{ticket} on lane-b")), "{waits}");
    assert!(waits.contains("40 minutes left"), "{waits}");

    let ended = world.deploy(&["stop"]).map(|_| status()).unwrap();
    assert_eq!(ended.value["outcome"], "stopped");
    assert_eq!(ended.value["waits_on"], serde_json::json!([]));
}
