//! Whole deploys (docs/design/worker.md, 9a): yardd's engine and its watch
//! over two real workers and a real listener, each host with a fake update
//! helper. A yardd that restarts is a new engine and a new watch over the
//! same store, with every worker's link closed.

use std::collections::BTreeMap;

use super::update_helper::{HOSTS, Lane, NEW, OLD, OWN_HOST, Yardd, request, yardd_restarting};
use super::*;
use crate::config::Live;
use crate::ports::clock::{Clock, fake::FakeClock};
use crate::service::deploy::{Engine, RehearsalState, Watch, apply_all};
use crate::store::{Caps, Deploy, DeployEnding, DeployStep, REVIEW_WORKER};
use crate::update_helper::testing::{Host, RUNNER_FAILED, Services};

mod left_out;
mod review_worker;
mod token;

/// What `yard caps` set on every host before the deploy.
const CAPS: Caps = Caps {
    lanes: 2,
    builds: 1,
};
const JOBS: u32 = 3;

/// The build yardd is of, and each lane host's worker with its own: a worker
/// has yardd's version only while the two are the same.
struct Builds {
    yardd: String,
    lanes: BTreeMap<String, (Arc<Worker>, String)>,
    /// The review worker, if one runs, and the host it runs on, whose build
    /// it has.
    review: Option<(Arc<Worker>, &'static str)>,
    /// The build every host starts on, and the worker that is no good on any
    /// other, if one is.
    from: &'static str,
    broken: Option<&'static str>,
}

impl Builds {
    fn set_versions(&self) {
        for (host, (worker, commit)) in &self.lanes {
            self.set_version(host, worker, commit);
        }
        if let Some((worker, on)) = &self.review {
            let commit = match *on == OWN_HOST {
                true => Some(&self.yardd),
                false => self.lanes.get(*on).map(|(_, commit)| commit),
            };
            if let Some(commit) = commit {
                self.set_version(REVIEW_WORKER, worker, commit);
            }
        }
    }

    fn set_version(&self, name: &str, worker: &Worker, commit: &str) {
        let good = commit == self.yardd && !(commit != self.from && self.broken == Some(name));
        *worker.version.lock().unwrap() = match good {
            true => protocol::VERSION.to_string(),
            false => format!("0.0.0+{commit}"),
        };
    }
}

struct World {
    /// The build every host starts on.
    from: &'static str,
    yardd: Yardd,
    builds: Arc<Mutex<Builds>>,
    /// The store as yardd's engine opens it.
    store: Store,
    clock: Arc<FakeClock>,
    config: Config,
    engine: Engine,
    watch: Watch,
    /// Each step in which yardd has restarted.
    restarted: Vec<DeployStep>,
}

fn close_links(shared: &Shared) {
    for host in HOSTS.into_iter().chain([REVIEW_WORKER]) {
        if let Some(connection) = shared.workers.get(host) {
            connection.close();
        }
    }
}

fn world(name: &str, broken: Option<&'static str>) -> World {
    world_on(name, Host::on(OLD, None), OLD, broken)
}

/// [`world`] after a kept deploy of [`NEW`], whose helpers keep [`OLD`].
fn deployed(name: &str, broken: Option<&'static str>) -> World {
    let world = world_on(name, Host::on(NEW, Some(OLD)), NEW, broken);
    let kept = serde_json::json!({
        "id": "deploy-0-3", "action": "keep", "commit": NEW, "outcome": "installed",
        "reason": null, "running": NEW, "from": null, "to": null,
    });
    std::fs::write(world.yardd.own.helper.result_file(), kept.to_string()).unwrap();
    world
}

fn world_on(name: &str, own: Host, from: &'static str, broken: Option<&'static str>) -> World {
    let builds = Arc::new(Mutex::new(Builds {
        yardd: from.to_string(),
        lanes: BTreeMap::new(),
        review: None,
        from,
        broken,
    }));
    let own = Host {
        yardds: true,
        ..own
    };
    let of = builds.clone();
    let database: Arc<Mutex<Option<PathBuf>>> = Arc::default();
    let at = database.clone();
    // yardd's own host starts yardd on `commit`; an undo puts the store's
    // copy back first, which is from before the install.
    let yardd = yardd_restarting(name, from, own, move |shared, commit| {
        if commit == from {
            let conn = rusqlite::Connection::open(at.lock().unwrap().as_ref().unwrap()).unwrap();
            conn.busy_timeout(wait::bound()).unwrap();
            let restored = conn
                .execute(
                    "UPDATE deploys SET step = 'yardd', ending = NULL,
                         request = 2 - rollback, told_at = NULL
                     WHERE ended_at IS NULL",
                    [],
                )
                .unwrap();
            assert_eq!(restored, 1);
        }
        let mut builds = of.lock().unwrap();
        builds.yardd = commit.to_string();
        builds.set_versions();
        let own = shared.helpers.own();
        shared.helpers.set(own, &commit[..12], "ghs_x");
        close_links(shared);
    });
    let config = crate::config::testing::parse(&yardd.text, &yardd.dir).unwrap();
    *database.lock().unwrap() = Some(config.database.clone());
    let clock = Arc::new(FakeClock::new(SystemClock.now()));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    for host in config.hosts.keys() {
        store.set_caps(host, CAPS).unwrap();
        store.set_job_cap(host, JOBS).unwrap();
    }
    let (engine, watch) = started(&yardd, &config, &clock, from);
    World {
        from,
        yardd,
        builds,
        store,
        clock,
        config,
        engine,
        watch,
        restarted: Vec::new(),
    }
}

/// What a yardd of build `build` starts with.
fn started(yardd: &Yardd, config: &Config, clock: &Arc<FakeClock>, build: &str) -> (Engine, Watch) {
    let engine = Engine::new(
        Live::from(config.clone()),
        yardd.dir.join("yard.toml"),
        clock.clone(),
        yardd.shared.clone(),
    )
    .checking(|_| Ok(()))
    .rehearsing(|_, _| RehearsalState::Cannot);
    let watch = Watch::new(yardd.own.helper.result_file()).of_build(&build[..12]);
    (engine, watch)
}

impl World {
    fn lane(&self, name: &'static str, on: Host) -> Lane {
        let builds = self.builds.clone();
        self.yardd.lane_as(name, on, move |worker, commit| {
            let mut builds = builds.lock().unwrap();
            let now = (worker.clone(), commit.to_string());
            builds.lanes.insert(name.to_string(), now);
            builds.set_versions();
        })
    }

    /// Both lane hosts, connected.
    fn lanes(&self) -> [Lane; 2] {
        let previous = (self.from == NEW).then_some(OLD);
        let lanes = HOSTS.map(|host| self.lane(host, Host::on(self.from, previous)));
        self.wait_for(&HOSTS);
        lanes
    }

    fn wait_for(&self, hosts: &[&str]) {
        wait_until("the workers to register", || {
            hosts.iter().all(|host| self.yardd.connected(host))
        });
    }

    fn begin(&self, without: &[&str]) -> Deploy {
        self.begin_to(NEW, without)
    }

    fn begin_to(&self, commit: &str, without: &[&str]) -> Deploy {
        let hosts: Vec<String> = self.config.hosts.keys().cloned().collect();
        let without: Vec<String> = without.iter().map(|host| host.to_string()).collect();
        self.store
            .begin_deploy_without(commit, &hosts, &without, self.config.own_repo())
            .unwrap()
            .unwrap()
    }

    /// A rollback of the hosts not in `without` to [`OLD`].
    fn go_back(&self, without: &[&str]) -> Deploy {
        let hosts: Vec<String> = self.config.hosts.keys().cloned().collect();
        let without: Vec<String> = without.iter().map(|host| host.to_string()).collect();
        self.store
            .begin_rollback(OLD, &hosts, &without, self.config.own_repo())
            .unwrap()
            .unwrap()
    }

    /// Serve `example/gears` too, with the repo served before named as yard's
    /// own, and give that one.
    fn serve_two(&mut self) -> String {
        let repos = &mut self.config.repos;
        let mut second = repos.values().next().unwrap().clone();
        second.base_branch = "main".to_string();
        let own = repos.keys().next().unwrap().clone();
        repos.insert("example/gears".to_string(), second);
        self.config.service.own_repo = Some(own.clone());
        own
    }

    /// yardd ends and starts again, on the build installed.
    fn restart(&mut self) {
        let build = self.builds.lock().unwrap().yardd.clone();
        (self.engine, self.watch) = started(&self.yardd, &self.config, &self.clock, &build);
        // A new yardd knows no caps.
        for host in self.config.hosts.keys() {
            self.yardd.shared.slots(host).set_cap(9);
            self.yardd.shared.slots(host).set_job_caps(None, None);
        }
        close_links(&self.yardd.shared);
    }

    /// One turn of the engine and one tick of the dispatcher's watch, after a
    /// restart when the deploy is in a step yardd has not restarted in. From
    /// the drain until the deploy ends no host may start a job or a build.
    fn turn(&mut self) {
        let before = self.store.deploy().unwrap();
        if let Some(deploy) = &before
            && !self.restarted.contains(&deploy.step)
        {
            self.restarted.push(deploy.step);
            self.restart();
        }
        self.engine.turn(&self.store).unwrap();
        self.no_job_can_start();
        let now = self.clock.monotonic();
        self.watch
            .check(&self.store, &self.yardd.shared.workers, Some("chief"), now)
            .unwrap();
    }

    fn no_job_can_start(&self) {
        let Some(deploy) = self.store.deploy().unwrap() else {
            return;
        };
        if deploy.step == DeployStep::Fetch {
            return;
        }
        for host in self.config.hosts.keys() {
            let slots = self.yardd.shared.slots(host);
            let caps = (slots.job_cap_is_zero(), slots.cap());
            assert_eq!(caps, (true, 0), "{host} in {:?}", deploy.step);
        }
    }

    /// Turn until `done`.
    fn drive(&mut self, what: &str, mut done: impl FnMut(&World) -> bool) {
        wait_until(what, || {
            self.turn();
            done(self)
        });
    }

    fn drive_to_end(&mut self) {
        self.drive("the deploy to end", |world| {
            world.store.deploy().unwrap().is_none()
        });
        // The engine finds it ended, whoever ended it.
        self.turn();
    }

    fn step(&self) -> Option<DeployStep> {
        self.store.deploy().unwrap().map(|deploy| deploy.step)
    }

    /// The caps from before the deploy hold again, in the store and in force.
    /// A worker just back is at zero until it sends its capacity and the
    /// dispatcher's next pass applies the caps, as here.
    fn assert_caps_are_back(&self) {
        for host in self.config.hosts.keys() {
            assert_eq!(self.store.caps(host).unwrap(), Some(CAPS), "{host}");
            assert_eq!(self.store.job_cap(host).unwrap(), Some(JOBS), "{host}");
        }
        wait_until("the caps to be in force", || {
            apply_all(&self.store, &self.config, &self.yardd.shared).unwrap();
            let mut hosts = self
                .config
                .hosts
                .keys()
                .filter(|host| *host == OWN_HOST || self.yardd.connected(host));
            hosts.all(|host| !self.yardd.shared.slots(host).job_cap_is_zero())
        });
        let own = self.yardd.shared.slots(OWN_HOST);
        assert_eq!(own.cap(), CAPS.builds);
    }

    /// The outcome of the newest deploy.
    fn outcome(&self) -> Option<String> {
        self.store.newest_deploy().unwrap().unwrap().1
    }

    /// A job that runs on `host`: yardd's own, since a worker that registers
    /// without a job of its host ends it as lost.
    fn job_on(&self, host: &str) -> crate::types::JobId {
        let ticket = crate::store::testing::ticket(&self.store, "one", &[]).id;
        let run = self.store.start_run(ticket, host).unwrap();
        let job = self.store.new_job(run, ticket, JobKind::Build).unwrap();
        self.store.set_job_handle(job.id, "1").unwrap();
        job.id
    }
}

#[test]
fn every_host_fetches_from_yards_own_repo_with_another_served() {
    let mut world = world("deploy-two-repos", None);
    let own = world.serve_two();
    world.restart();
    let lanes = world.lanes();
    world.begin(&[]);
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));
    assert_eq!(world.yardd.shared.helpers.asked_for(), Some(own));
    drop(lanes);
}

/// The config changes before the fetch, and yardd restarts in each step.
#[test]
fn a_deploy_fetches_from_the_own_repo_it_began_with_after_a_reload_and_a_restart() {
    for (name, now) in [
        ("deploy-repo-changed", Some("example/gears")),
        ("deploy-repo-unset", None),
    ] {
        let mut world = world(name, None);
        let own = world.serve_two();
        world.restart();
        let lanes = world.lanes();
        world.begin(&[]);
        world.config.service.own_repo = now.map(str::to_string);
        world.restart();
        world.drive_to_end();
        assert_eq!(world.outcome().as_deref(), Some("done"), "{name}");
        assert_eq!(world.yardd.shared.helpers.asked_for(), Some(own), "{name}");
        drop(lanes);
    }
}

#[test]
fn a_deploy_changes_every_host_with_a_yardd_restart_in_each_step() {
    let mut world = world("deploy-whole", None);
    let lanes = world.lanes();
    let deploy = world.begin(&[]);
    let job = world.job_on(OWN_HOST);

    world.drive("the drain", |world| world.step() == Some(DeployStep::Drain));
    for _ in 0..3 {
        world.turn();
    }
    // The drain waits for the job, and nothing is installed meanwhile.
    assert_eq!(world.step(), Some(DeployStep::Drain));
    assert_eq!(world.yardd.own.taken().len(), 1);
    world
        .store
        .finish_job(job, JobState::Succeeded, "log", None)
        .unwrap();
    world.clock.advance(Duration::from_secs(120));
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("done"));
    let steps = [
        DeployStep::Fetch,
        DeployStep::Drain,
        DeployStep::Yardd,
        DeployStep::Workers,
        DeployStep::Caps,
    ];
    assert_eq!(world.restarted, steps);
    // Each step was done once, under its own id, for all the restarts.
    let id = |n: u32| format!("{}-{n}", deploy.name());
    let own = [
        request("fetch", &id(1)),
        request("install", &id(2)),
        request("keep", &id(3)),
    ];
    assert_eq!(world.yardd.own.taken(), own);
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, NEW);
    world.wait_for(&HOSTS);
    for lane in &lanes {
        assert_eq!(lane.fake.taken(), own[..2]);
        assert_eq!(lane.installed(), NEW);
    }
    world.assert_caps_are_back();
    let told = world.yardd.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("is done"), "{}", told[0]);
    assert!(told[0].contains("paused for 2 minutes"), "{}", told[0]);
    // The fakes' build is an older one, without the command.
    let line = "\nnot rehearsed: this build cannot\n";
    assert!(told[0].contains(line), "{}", told[0]);
}

/// Until the rehearsal has passed nothing drains: a stop ends it, a restarted
/// yardd runs it again from the start, and a failure ends the deploy.
#[test]
fn a_rehearsal_that_is_stopped_restarted_or_fails_changes_nothing() {
    let mut world = world("deploy-rehearsal", None);
    let _lanes = world.lanes();
    world.restarted.push(DeployStep::Fetch);
    let job = world.job_on(OWN_HOST);
    let (began, begun) = std::sync::mpsc::channel();
    let (over, ended) = std::sync::mpsc::channel();
    let staged = world.yardd.own.helper.dir.join("builds").join(NEW);
    // It runs until it is told to end.
    let waiting = |world: &World| {
        let (engine, _) = started(&world.yardd, &world.config, &world.clock, OLD);
        let (began, over, staged) = (began.clone(), over.clone(), staged.clone());
        engine.rehearsing(move |yardd, cancelled| {
            assert_eq!(yardd, staged.join("yardd"));
            began.send(()).unwrap();
            while !cancelled.load(std::sync::atomic::Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(5));
            }
            over.send(()).unwrap();
            RehearsalState::Stopped
        })
    };

    world.engine = waiting(&world);
    world.begin(&[]);
    world.drive("the rehearsal", |_| begun.try_recv().is_ok());
    world.turn();
    assert_eq!(world.step(), Some(DeployStep::Fetch));
    world.store.stop_deploy().unwrap();
    world.turn();
    ended.recv_timeout(wait::bound()).unwrap();

    world.begin(&[]);
    world.drive("the next rehearsal", |_| begun.try_recv().is_ok());
    world.engine = waiting(&world);
    ended.recv_timeout(wait::bound()).unwrap();
    world.drive("the rehearsal again", |_| begun.try_recv().is_ok());
    assert_eq!(world.step(), Some(DeployStep::Fetch));

    let (engine, _) = started(&world.yardd, &world.config, &world.clock, OLD);
    world.engine = engine.rehearsing(|_, _| RehearsalState::Failed {
        reason: "migration".to_string(),
        detail: "a row it cannot move".to_string(),
        measured: None,
    });
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("failed"));
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, OLD);
    let taken = world.yardd.own.taken();
    assert!(!taken.iter().any(|it| it.0 == "install"), "{taken:?}");
    world.assert_caps_are_back();
    let running = world.store.unfinished_jobs_on(OWN_HOST).unwrap();
    assert_eq!(running.len(), 1, "job {job:?} goes on");
    let told = world.yardd.told();
    assert_eq!(told.len(), 1, "{told:?}");
    for said in [
        "nothing was changed",
        "Rehearsal failed: migration: a row it cannot move",
    ] {
        assert!(told[0].contains(said), "{said}: {}", told[0]);
    }
}

#[test]
fn a_left_out_review_service_is_named_in_the_deploy_result() {
    let mut world = world("deploy-review-warning", None);
    let lanes = world.lanes();
    lanes[0].fake.host.lock().unwrap().review_warning =
        Some("review services down: yard-review-worker.service".to_string());
    world.begin(&[REVIEW_WORKER]);
    world.drive("the kept deploy to reach its last step", |world| {
        world.step() == Some(DeployStep::Caps)
    });
    // A new yardd loses its in-memory reports and learns them on reconnect.
    world.yardd.shared.helpers.forget_installs();
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));
    let told = world.yardd.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains(HOSTS[0]), "{told:?}");
    assert!(told[0].contains("yard-review-worker.service"), "{told:?}");
    let requests = &lanes[0].fake.host.lock().unwrap().taken;
    assert!(
        requests
            .iter()
            .any(|request| request["action"] == "install" && request["review_left_out"] == true)
    );
}

#[test]
fn a_host_that_does_not_come_back_has_the_deploy_undone_on_every_host() {
    let mut world = world("deploy-undone", Some(HOSTS[1]));
    let lanes = world.lanes();
    let deploy = world.begin(&[]);
    world.drive("the first host to be back on the new build", |world| {
        world.step() == Some(DeployStep::Workers)
            && world.yardd.connected(HOSTS[0])
            && lanes.iter().all(|lane| lane.installed() == NEW)
    });
    for _ in 0..3 {
        world.turn();
    }
    // It has five minutes, and yardd chooses nothing before them.
    world.clock.advance(Duration::from_secs(4 * 60 + 59));
    world.turn();
    let waiting = world.store.deploy().unwrap().unwrap();
    assert_eq!(waiting.ending, None);
    assert!(!world.yardd.connected(HOSTS[1]));
    world.clock.advance(Duration::from_secs(1));
    world.engine.turn(&world.store).unwrap();
    let id = |n: u32| format!("{}-{n}", deploy.name());
    if let Some(now) = world.store.deploy().unwrap() {
        // The restored store may be back by now.
        assert_ne!(now.ending, Some(DeployEnding::Keep));
    }
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("rolled back"));
    world.wait_for(&HOSTS);
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, OLD);
    let own = [
        request("fetch", &id(1)),
        request("install", &id(2)),
        request("undo", &id(3)),
    ];
    assert_eq!(world.yardd.own.taken(), own);
    for lane in &lanes {
        assert_eq!(lane.installed(), OLD);
        assert_eq!(lane.fake.taken()[..2], own[..2]);
        assert_eq!(lane.fake.taken()[2], request("previous", &id(3)));
    }
    world.assert_caps_are_back();
    let told = world.yardd.told();
    assert!(
        told.iter().any(|post| post.contains("was rolled back")),
        "{told:?}"
    );
}

#[test]
fn a_connected_worker_whose_helper_puts_the_old_build_back_undoes_the_deploy() {
    let mut world = world("deploy-watched", None);
    let lanes = world.lanes();
    let services = |now| lanes[1].fake.host.lock().unwrap().services = now;
    services(Services::Watched);
    let deploy = world.begin(&[]);
    world.drive("the second host's helper to watch the new build", |world| {
        world.step() == Some(DeployStep::Workers) && lanes[1].installed() == NEW
    });
    let (new_worker, _dir) = world.yardd.started_worker(HOSTS[1], &lanes[1]);
    world.drive("both workers on the new build", |world| {
        HOSTS.iter().all(|host| world.yardd.connected(host))
    });
    // Both are connected, but one helper has not said that its host is good.
    // The turns take longer than the first host's answer.
    for _ in 0..20 {
        world.turn();
        std::thread::sleep(Duration::from_millis(10));
    }
    let waiting = world.store.deploy().unwrap().unwrap();
    assert_eq!(waiting.step, DeployStep::Workers);
    assert_eq!(waiting.ending, None);

    // The runner fails: the helper stops the new worker and goes back.
    new_worker.restart.store(true, Ordering::SeqCst);
    services(Services::RunnerFailed);
    wait_until("the helper to put the old build back", || {
        lanes[1].fake.helper.answer().is_ok_and(|last| {
            last.outcome == "restored" && last.reason.as_deref() == Some(RUNNER_FAILED)
        })
    });
    if let Some(connection) = world.yardd.shared.workers.get(HOSTS[1]) {
        connection.close();
    }
    world.clock.advance(Duration::from_secs(4 * 60 + 59));
    world.turn();
    assert_eq!(world.store.deploy().unwrap().unwrap().ending, None);
    world.clock.advance(Duration::from_secs(1));
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("rolled back"));
    world.wait_for(&HOSTS);
    let id = |n: u32| format!("{}-{n}", deploy.name());
    let own = [
        request("fetch", &id(1)),
        request("install", &id(2)),
        request("undo", &id(3)),
    ];
    assert_eq!(world.yardd.own.taken(), own);
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, OLD);
    for lane in &lanes {
        assert_eq!(lane.installed(), OLD);
        assert_eq!(lane.fake.taken()[..2], own[..2]);
    }
    world.assert_caps_are_back();
}

#[test]
fn the_drain_waits_for_a_job_being_started_and_not_for_a_queued_one() {
    let mut world = world("deploy-starting", None);
    let _lanes = world.lanes();
    let ticket = crate::store::testing::ticket(&world.store, "one", &[]).id;
    let run = world.store.start_run(ticket, OWN_HOST).unwrap();
    let [starting, queued] =
        [JobKind::Build, JobKind::Fix].map(|kind| world.store.new_job(run, ticket, kind).unwrap());
    let slots = world.yardd.shared.slots(OWN_HOST);
    let ask = crate::service::gate::JobAsk {
        ticket: Some(ticket),
        repo: "yard".to_string(),
        fix: false,
    };
    slots.reserve_job(&starting.key, None, ask);
    world.begin(&[]);
    world.drive("the drain", |world| world.step() == Some(DeployStep::Drain));
    for _ in 0..3 {
        world.turn();
    }
    assert_eq!(world.step(), Some(DeployStep::Drain));
    assert_eq!(world.yardd.own.taken().len(), 1);

    slots.free_key(&starting.key);
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));
    let left = world.store.unfinished_jobs_on(OWN_HOST).unwrap();
    assert!(left.iter().any(|job| job.key == queued.key));
}

#[test]
fn a_host_that_cannot_fetch_fails_the_deploy_with_nothing_changed() {
    let mut world = world("deploy-no-fetch", None);
    let lanes = world.lanes();
    lanes[1].fake.host.lock().unwrap().no_fetch = Some("the disk is full".to_string());
    let deploy = world.begin(&[]);
    let job = world.job_on(OWN_HOST);
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("failed"));
    assert_eq!(world.restarted, [DeployStep::Fetch]);
    let fetch = [request("fetch", &format!("{}-1", deploy.name()))];
    assert_eq!(world.yardd.own.taken(), fetch);
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, OLD);
    assert_eq!(lanes[1].fake.taken(), fetch);
    // The other may not have begun when the first one's refusal ends it.
    assert!(fetch.starts_with(&lanes[0].fake.taken()));
    for lane in &lanes {
        assert_eq!(lane.installed(), OLD);
    }
    world.wait_for(&HOSTS);
    world.assert_caps_are_back();
    let running = world.store.unfinished_jobs_on(OWN_HOST).unwrap();
    assert_eq!(running.len(), 1, "job {job:?} goes on");
    let told = world.yardd.told();
    assert_eq!(told.len(), 1, "{told:?}");
    for said in ["nothing was changed", HOSTS[1], "the disk is full"] {
        assert!(told[0].contains(said), "{said}: {}", told[0]);
    }
}

#[test]
fn a_config_the_new_build_refuses_or_a_host_gone_two_minutes_changes_nothing() {
    let mut refused = world("deploy-config", None);
    let _lanes = refused.lanes();
    refused.restarted.push(DeployStep::Fetch);
    refused.begin(&[]);
    let (engine, _) = started(&refused.yardd, &refused.config, &refused.clock, OLD);
    let staged = refused.yardd.own.helper.dir.join("builds").join(NEW);
    refused.engine = engine.checking(move |yard| {
        assert_eq!(yard, staged.join("yard"));
        Err("unknown key: lanez".to_string())
    });
    refused.drive_to_end();

    let mut gone = world("deploy-gone", None);
    let _lane = gone.lane(HOSTS[0], Host::on(OLD, None));
    gone.wait_for(&HOSTS[..1]);
    gone.restarted.push(DeployStep::Fetch);
    gone.begin(&[]);
    gone.turn();
    gone.clock.advance(Duration::from_secs(119));
    gone.turn();
    assert_eq!(gone.step(), Some(DeployStep::Fetch), "it may come back");
    gone.clock.advance(Duration::from_secs(1));
    gone.drive_to_end();

    for (world, why) in [(&refused, "unknown key: lanez"), (&gone, HOSTS[1])] {
        assert_eq!(world.outcome().as_deref(), Some("failed"));
        assert_eq!(world.yardd.own.host.lock().unwrap().installed, OLD);
        assert_eq!(world.yardd.own.taken().len(), 1);
        world.assert_caps_are_back();
        let told = world.yardd.told();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains(why), "{why}: {}", told[0]);
    }
}

#[test]
fn a_host_left_out_gets_the_build_when_it_connects_after_the_deploy() {
    let mut world = world("deploy-without", None);
    let first = world.lane(HOSTS[0], Host::on(OLD, None));
    world.wait_for(&HOSTS[..1]);
    let deploy = world.begin(&HOSTS[1..]);
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));
    assert_eq!(first.installed(), NEW);
    let told = world.yardd.told();
    let left_out = format!("Left out: {}", HOSTS[1]);
    assert!(told[0].contains(&left_out), "{}", told[0]);

    let second = world.lane(HOSTS[1], Host::on(OLD, None));
    world.wait_for(&HOSTS);
    assert_eq!(second.installed(), NEW);
    let id = format!("{}-4", deploy.name());
    let wanted = [
        request("previous", &id),
        request("fetch", &format!("{id}-fetch")),
        request("install", &format!("{id}-install")),
    ];
    assert_eq!(second.fake.taken(), wanted);
}

#[test]
fn a_rollback_puts_the_build_before_back_on_every_host_and_fetches_nothing() {
    let mut world = deployed("rollback-whole", None);
    let lanes = world.lanes();
    let deploy = world.go_back(&[]);
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("done"));
    let steps = [
        DeployStep::Fetch,
        DeployStep::Drain,
        DeployStep::Yardd,
        DeployStep::Workers,
        DeployStep::Caps,
    ];
    assert_eq!(world.restarted, steps);
    let id = |n: u32| format!("{}-{n}", deploy.name());
    let own = [request("previous", &id(1)), request("keep", &id(2))];
    assert_eq!(world.yardd.own.taken(), own);
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, OLD);
    world.wait_for(&HOSTS);
    for lane in &lanes {
        assert_eq!(lane.fake.taken(), own[..1]);
        assert_eq!(lane.installed(), OLD);
    }
    world.assert_caps_are_back();
    let told = world.yardd.told();
    assert_eq!(told.len(), 1, "{told:?}");
    for said in ["runs the older build", &format!("a rollback to {OLD}")] {
        assert!(told[0].contains(said), "{said}: {}", told[0]);
    }
    assert!(!told[0].contains("ehears"), "{}", told[0]);
}

#[test]
fn a_rollback_a_host_does_not_come_back_from_is_undone_on_every_host() {
    let mut world = deployed("rollback-undone", Some(HOSTS[1]));
    let lanes = world.lanes();
    let deploy = world.go_back(&[]);
    world.drive("the first host to be back on the older build", |world| {
        world.step() == Some(DeployStep::Workers)
            && world.yardd.connected(HOSTS[0])
            && lanes.iter().all(|lane| lane.installed() == OLD)
    });
    for _ in 0..3 {
        world.turn();
    }
    world.clock.advance(Duration::from_secs(5 * 60));
    world.drive_to_end();

    assert_eq!(world.outcome().as_deref(), Some("rolled back"));
    world.wait_for(&HOSTS);
    let id = |n: u32| format!("{}-{n}", deploy.name());
    let own = [request("previous", &id(1)), request("undo", &id(2))];
    assert_eq!(world.yardd.own.taken(), own);
    assert_eq!(world.yardd.own.host.lock().unwrap().installed, NEW);
    for lane in &lanes {
        assert_eq!(lane.installed(), NEW);
    }
    world.assert_caps_are_back();
    let told = world.yardd.told();
    for said in ["was undone", "The newer build", "a rollback to"] {
        assert!(told.iter().any(|post| post.contains(said)), "{told:?}");
    }
}

#[test]
fn a_host_left_out_of_a_rollback_gets_the_older_build_when_it_connects() {
    let mut world = deployed("rollback-without", None);
    let first = world.lane(HOSTS[0], Host::on(NEW, Some(OLD)));
    world.wait_for(&HOSTS[..1]);
    let deploy = world.go_back(&HOSTS[1..]);
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));
    assert_eq!(first.installed(), OLD);
    let told = world.yardd.told();
    let left_out = format!("Left out: {}", HOSTS[1]);
    assert!(told[0].contains(&left_out), "{}", told[0]);
    // Not connected, it can be given no job.
    assert!(!world.yardd.connected(HOSTS[1]));

    let second = world.lane(HOSTS[1], Host::on(NEW, Some(OLD)));
    world.wait_for(&HOSTS);
    assert_eq!(second.installed(), OLD);
    let wanted = [request("previous", &format!("{}-3", deploy.name()))];
    assert_eq!(second.fake.taken(), wanted);
}

#[test]
fn a_left_out_host_that_can_no_longer_fetch_the_older_build_gets_the_next_one() {
    const OTHER: &str = "cccccccccccccccccccccccccccccccccccccccc";
    const NEXT: &str = "dddddddddddddddddddddddddddddddddddddddd";
    const TOO_OLD: &str = "commit not among main's last 50";
    let mut world = deployed("rollback-too-old", None);
    let _first = world.lane(HOSTS[0], Host::on(NEW, Some(OLD)));
    world.wait_for(&HOSTS[..1]);
    world.go_back(&HOSTS[1..]);
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));

    // It missed the deploy before too, so its helper keeps another build.
    let on = Host {
        no_fetch: Some(TOO_OLD.to_string()),
        ..Host::on(OTHER, None)
    };
    let second = world.lane(HOSTS[1], on);
    wait_until("the chief to be told", || {
        world.yardd.told().iter().any(|told| told.contains(TOO_OLD))
    });
    assert!(!world.yardd.connected(HOSTS[1]));
    assert_eq!(second.installed(), OTHER);

    // The next deploy is of a commit its helper takes.
    second.fake.host.lock().unwrap().no_fetch = None;
    world.restarted.clear();
    world.begin_to(NEXT, &HOSTS[1..]);
    world.drive_to_end();
    assert_eq!(world.outcome().as_deref(), Some("done"));
    world.wait_for(&HOSTS);
    assert_eq!(second.installed(), NEXT);
}

#[test]
fn a_rollback_whose_older_build_is_gone_or_refuses_the_config_changes_nothing() {
    let mut refused = deployed("rollback-config", None);
    let _lanes = refused.lanes();
    refused.restarted.push(DeployStep::Fetch);
    refused.go_back(&[]);
    let (engine, _) = started(&refused.yardd, &refused.config, &refused.clock, NEW);
    let saved = refused.yardd.own.helper.dir.join("saved-0/yard");
    refused.engine = engine.checking(move |yard| {
        assert_eq!(yard, saved);
        Err("unknown key: lanez".to_string())
    });
    refused.drive_to_end();

    // Its helper keeps no build from before.
    let mut gone = world_on("rollback-gone", Host::on(NEW, None), NEW, None);
    let _others = gone.lanes();
    gone.go_back(&[]);
    gone.drive_to_end();

    for (world, why) in [
        (&refused, "older build's `config check` refuses"),
        (&gone, "no longer keeps that build"),
    ] {
        assert_eq!(world.outcome().as_deref(), Some("failed"));
        assert_eq!(world.yardd.own.host.lock().unwrap().installed, NEW);
        assert!(world.yardd.own.taken().is_empty());
        world.assert_caps_are_back();
        let told = world.yardd.told();
        assert_eq!(told.len(), 1, "{told:?}");
        for said in [why, "nothing was changed", "a rollback to"] {
            assert!(told[0].contains(said), "{said}: {}", told[0]);
        }
    }
}
