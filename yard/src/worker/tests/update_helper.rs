//! Two real workers and a real listener, each host with a fake update
//! helper: what yardd has their helpers do (docs/design/worker.md, 9a).

use super::*;
use crate::ports::job_runner::LaneToken;
use crate::service::deploy::HostUpdate;
use crate::store::{DeployStep, PostFilter, PostKind};
use crate::update_helper::testing::{FakeHelper, Host};
use crate::update_helper::{Action, Answer, Helper, OrderKind, UpdateOrder};

pub(super) const OLD: &str = "1111111111111111111111111111111111111111";
pub(super) const NEW: &str = "2222222222222222222222222222222222222222";
const THIRD: &str = "3333333333333333333333333333333333333333";
pub(super) const HOSTS: [&str; 2] = ["lane-host", "second-host"];
pub(super) const OWN_HOST: &str = "yardd-host";

/// yardd's listener with two lane hosts and a chief, and yardd's own host.
pub(super) struct Yardd {
    pub(super) shared: Arc<Shared>,
    pub(super) store: Store,
    pub(super) addr: String,
    pub(super) own: FakeHelper,
    pub(super) text: String,
    pub(super) dir: TempDir,
    /// The config the listener serves from, which a test may reload.
    pub(super) config: crate::config::Live,
}

/// One lane host: its worker, serving, and its helper.
pub(super) struct Lane {
    pub(super) worker: Arc<Worker>,
    pub(super) fake: FakeHelper,
    _dir: TempDir,
}

pub(super) fn quick(dir: &Path) -> Helper {
    Helper {
        dir: dir.join("yard-update"),
        every: Duration::from_millis(5),
        limit: wait::bound(),
    }
}

/// A yardd of `build`, whose own host has `own`'s builds.
fn yardd(name: &str, build: &str, own: Host) -> Yardd {
    yardd_restarting(name, build, own, |_, _| {})
}

/// [`yardd`], where `restarted` is called with each build its own host's
/// helper puts in place.
pub(super) fn yardd_restarting(
    name: &str,
    build: &str,
    own: Host,
    restarted: impl Fn(&Shared, &str) + Send + 'static,
) -> Yardd {
    let dir = temp_dir(name);
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = tcp.local_addr().unwrap().to_string();
    // yardd's own host runs no worker here.
    let second = format!(
        "[hosts.{OWN_HOST}]\nlanes = 1\nbuilds = 1\n\n\
         [hosts.{}]\nlanes = 2\nbuilds = 1\nworker_token = {:?}\n\n[github]\n",
        HOSTS[1],
        dir.join("yardd.token")
    );
    let own_host = format!("\nhost = {OWN_HOST:?}\n");
    let text = yard_text(&dir, &addr)
        .replacen("[github]\n", &second, 1)
        .replacen("\nhost = \"lane-host\"\n", &own_host, 1)
        + "\n[roles]\nstandup_chair = \"chief\"\n\n\
           [roles.chief]\nactivations = false\nchief = true\n";
    let config = crate::config::testing::parse(&text, &dir).unwrap();
    let shared = Arc::new(Shared::new(1));
    let on = shared.clone();
    let own = FakeHelper::start(&quick(&dir).dir, own, move |commit| restarted(&on, commit));
    let short = &build[..12];
    shared.helpers.set(own.helper.clone(), short, "ghs_x");
    let live = crate::config::Live::from(config.clone());
    let listener = Listener {
        config: live.clone(),
        yard: yard_binary(),
        shared: shared.clone(),
        silence: crate::service::workers::SILENCE,
        register_timeout: crate::service::workers::REGISTER_TIMEOUT,
    };
    std::thread::spawn(move || listener.serve(tcp));
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    Yardd {
        shared,
        store,
        addr,
        own,
        text,
        dir,
        config: live,
    }
}

impl Yardd {
    /// The lane host `name` with `builds`, whose worker runs. Its worker is
    /// of yardd's build once the helper has put `build` in place.
    fn lane(&self, name: &str, builds: Host, build: &'static str) -> Lane {
        self.lane_as(name, builds, move |worker, commit| {
            *worker.version.lock().unwrap() = match commit == build {
                true => protocol::VERSION.to_string(),
                false => format!("0.0.0+{commit}"),
            };
        })
    }

    /// The lane host `name` with `builds`, whose worker runs. `is` is called
    /// with the build installed, now and each time the helper puts another
    /// in place, and sets the worker's version.
    pub(super) fn lane_as(
        &self,
        name: &str,
        builds: Host,
        is: impl Fn(&Arc<Worker>, &str) + Send + 'static,
    ) -> Lane {
        let dir = temp_dir(name);
        let mut config = worker_config(&dir, &self.addr, RIGHT);
        config.host = name.to_string();
        config.helper = quick(&dir);
        let at = config.helper.dir.clone();
        let mut worker = Worker::new(config).unwrap();
        worker.backoff_min = Duration::from_millis(10);
        worker.backoff_max = Duration::from_millis(50);
        let worker = Arc::new(worker);
        is(&worker, &builds.installed);
        let restarted = worker.clone();
        let fake = FakeHelper::start(&at, builds, move |commit| is(&restarted, commit));
        let serving = worker.clone();
        std::thread::spawn(move || drop(serving.run()));
        Lane {
            worker,
            fake,
            _dir: dir,
        }
    }

    /// The worker that `lane`'s helper started on yardd's build, serving
    /// beside the one it replaces, which still waits for the helper's answer.
    pub(super) fn started_worker(&self, name: &str, lane: &Lane) -> (Arc<Worker>, TempDir) {
        let dir = temp_dir(name);
        let mut config = worker_config(&dir, &self.addr, RIGHT);
        config.host = name.to_string();
        config.helper = lane.fake.helper.clone();
        let mut worker = Worker::new(config).unwrap();
        worker.backoff_min = Duration::from_millis(10);
        worker.backoff_max = Duration::from_millis(50);
        let worker = Arc::new(worker);
        let serving = worker.clone();
        std::thread::spawn(move || drop(serving.run()));
        (worker, dir)
    }

    pub(super) fn connected(&self, host: &str) -> bool {
        self.shared.workers.get(host).is_some()
    }

    fn ask(&self, host: &str, order: &UpdateOrder) -> Answer {
        self.shared
            .helpers
            .ask_host(&self.shared.workers, host, order)
            .unwrap()
    }

    /// Ask yardd's own helper, and wait for its answer.
    fn ask_own(&self, deploy: i64, action: &Action) -> Answer {
        let id = self.store.deploy_request(deploy).unwrap();
        self.shared
            .helpers
            .request_own(id.as_deref().unwrap(), action)
            .unwrap();
        let mut last = None;
        wait_until("yardd's own helper to answer", || {
            last = self.shared.helpers.own_answer().ok();
            last.as_ref()
                .is_some_and(|last| last.id == id && last.outcome != "working")
        });
        last.unwrap()
    }

    /// A deploy of [`NEW`] that yardd undid by its own helper: yardd runs
    /// [`OLD`] again. The id of the order each host then gets.
    fn rolled_back(&self) -> String {
        let hosts = HOSTS.map(str::to_string);
        let deploy = self.store.begin_deploy(NEW, &hosts).unwrap().unwrap();
        self.store
            .deploy_step(deploy.id, DeployStep::Yardd)
            .unwrap();
        let commit = OLD.to_string();
        let answer = self.ask_own(
            deploy.id,
            &Action::Previous {
                commit,
                review_left_out: false,
            },
        );
        assert_eq!(answer.outcome, "installed");
        assert!(self.store.end_deploy(deploy.id, "rolled back").unwrap());
        format!("{}-2", deploy.name())
    }

    /// What the chief was told.
    pub(super) fn told(&self) -> Vec<String> {
        let filter = PostFilter {
            addressee: "chief",
            after: 0,
            kind: Some(PostKind::Alert),
            open_questions: false,
        };
        let posts = self.store.read_posts(&filter).unwrap();
        posts
            .into_iter()
            .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
            .collect()
    }

    /// Register once as `lane-host` of another build, with `token`: yardd's
    /// refusal.
    fn refusal(&self, token: &str) -> (String, Option<UpdateOrder>) {
        let stream = TcpStream::connect(&self.addr).unwrap();
        stream.set_read_timeout(Some(wait::bound())).unwrap();
        let mut worker = FakeYardd {
            reader: BufReader::new(stream.try_clone().unwrap()),
            stream,
        };
        worker.send(&Message::Register {
            host: HOSTS[0].to_string(),
            token: token.to_string(),
            version: "0.0.0+other".to_string(),
            build: "other".to_string(),
            clones: self.dir.join("c"),
            worktrees: self.dir.join("w"),
            guards: Some(Vec::new()),
            update: None,
            jobs: Vec::new(),
            pinned: false,
            tools: None,
            scope: Default::default(),
        });
        match worker.recv("the refusal") {
            Message::Refused { reason, update } => (reason, update),
            other => panic!("{other:?}"),
        }
    }
}

impl Lane {
    pub(super) fn installed(&self) -> String {
        self.fake.host.lock().unwrap().installed.clone()
    }
}

pub(super) fn request(action: &str, id: &str) -> (String, String) {
    (action.to_string(), id.to_string())
}

#[test]
fn both_hosts_fetch_when_asked_and_install_when_yardd_refuses_their_old_build() {
    let yardd = yardd("update-install", NEW, Host::on(OLD, None));
    let lanes = HOSTS.map(|host| yardd.lane(host, Host::on(OLD, None), NEW));
    // Before the deploy they run yardd's build, whatever it is called.
    for lane in &lanes {
        *lane.worker.version.lock().unwrap() = protocol::VERSION.to_string();
    }
    wait_until("both workers to register", || {
        HOSTS.iter().all(|host| yardd.connected(host))
    });

    let hosts = HOSTS.map(str::to_string);
    let deploy = yardd.store.begin_deploy(NEW, &hosts).unwrap().unwrap();
    let fetch = UpdateOrder {
        id: yardd.store.deploy_request(deploy.id).unwrap().unwrap(),
        action: OrderKind::Fetch,
        commit: NEW.to_string(),
        token: Some(LaneToken("ghs_x".to_string())),
        review_left_out: false,
    };
    for host in HOSTS {
        let answer = yardd.ask(host, &fetch);
        assert_eq!(answer.outcome, "fetched", "{host}");
        // Asked again, it is the same answer and no second download.
        assert_eq!(yardd.ask(host, &fetch), answer);
    }
    for lane in &lanes {
        assert_eq!(lane.fake.taken(), [request("fetch", &fetch.id)]);
        let taken = lane.fake.host.lock().unwrap().taken.clone();
        assert_eq!(taken[0]["token"], "ghs_x");
        assert_eq!(lane.installed(), OLD);
    }

    // yardd's own host fetches and installs, and yardd starts again on the
    // new build: every worker is of the old one.
    let commit = || NEW.to_string();
    let token = LaneToken("ghs_x".to_string());
    let action = Action::Fetch {
        commit: commit(),
        token,
    };
    assert_eq!(yardd.ask_own(deploy.id, &action).outcome, "fetched");
    yardd
        .store
        .deploy_step(deploy.id, DeployStep::Yardd)
        .unwrap();
    let install = yardd.ask_own(
        deploy.id,
        &Action::Install {
            commit: commit(),
            review_left_out: false,
        },
    );
    assert_eq!(install.outcome, "installed");
    let id = install.id.unwrap();
    for (host, lane) in HOSTS.iter().zip(&lanes) {
        *lane.worker.version.lock().unwrap() = format!("0.0.0+{OLD}");
        yardd.shared.workers.get(host).unwrap().close();
    }
    wait_until("both workers to be back on yardd's build", || {
        HOSTS
            .iter()
            .zip(&lanes)
            .all(|(host, lane)| lane.installed() == NEW && yardd.connected(host))
    });
    for lane in &lanes {
        let wanted = [request("fetch", &fetch.id), request("install", &id)];
        assert_eq!(lane.fake.taken(), wanted);
    }
    assert_eq!(yardd.told(), Vec::<String>::new());
}

#[test]
fn a_host_whose_previous_is_another_build_fetches_and_installs_the_old_one() {
    let yardd = yardd("update-back", OLD, Host::on(NEW, Some(OLD)));
    let id = yardd.rolled_back();
    let first = yardd.lane(HOSTS[0], Host::on(NEW, Some(OLD)), OLD);
    let second = yardd.lane(HOSTS[1], Host::on(NEW, Some(THIRD)), OLD);
    wait_until("both workers to be back on the old build", || {
        HOSTS.iter().all(|host| yardd.connected(host))
    });
    assert_eq!([first.installed(), second.installed()], [OLD, OLD]);
    assert_eq!(first.fake.taken(), [request("previous", &id)]);
    let fell_back = [
        request("previous", &id),
        request("fetch", &format!("{id}-fetch")),
        request("install", &format!("{id}-install")),
    ];
    assert_eq!(second.fake.taken(), fell_back);
    assert_eq!(yardd.told(), Vec::<String>::new());
}

/// Its machine slept through both deploys, so its worker is two builds old
/// when it connects. A worker let in on it could be given a ticket.
#[test]
fn a_host_that_slept_through_two_deploys_is_let_in_only_on_the_newest_build() {
    let yardd = yardd("update-slept", THIRD, Host::on(THIRD, Some(NEW)));
    let slept = [HOSTS[1].to_string()];
    for commit in [NEW, THIRD] {
        let deploy = yardd.store.begin_deploy(commit, &[]).unwrap().unwrap();
        assert!(yardd.store.leave_out_asleep(deploy.id, &slept).unwrap());
        yardd
            .store
            .deploy_step(deploy.id, DeployStep::Workers)
            .unwrap();
        assert!(yardd.store.confirm_deploy(deploy.id).unwrap());
        assert!(yardd.store.end_deploy(deploy.id, "done").unwrap());
    }
    let (shared, early) = (yardd.shared.clone(), Arc::new(AtomicBool::new(false)));
    let seen = early.clone();
    let lane = yardd.lane_as(HOSTS[1], Host::on(OLD, None), move |worker, commit| {
        if shared.workers.get(HOSTS[1]).is_some() {
            seen.store(true, Ordering::SeqCst);
        }
        *worker.version.lock().unwrap() = match commit == THIRD {
            true => protocol::VERSION.to_string(),
            false => format!("0.0.0+{commit}"),
        };
    });
    wait_until("the worker to be let in", || yardd.connected(HOSTS[1]));
    assert_eq!(lane.installed(), THIRD);
    assert!(!early.load(Ordering::SeqCst), "let in on an old build");
    wait_until("its update to be over", || {
        yardd.shared.helpers.update_of(HOSTS[1]).is_none()
    });
    assert_eq!(yardd.told(), Vec::<String>::new());
}

#[test]
fn a_host_whose_fallback_is_refused_stays_out_and_the_chief_hears_once() {
    for refused in ["fetch", "install"] {
        let yardd = yardd("update-out", OLD, Host::on(NEW, Some(OLD)));
        let id = yardd.rolled_back();
        let first = yardd.lane(HOSTS[0], Host::on(NEW, Some(OLD)), OLD);
        let why = format!("the {refused} check is red");
        let mut builds = Host::on(NEW, Some(THIRD));
        match refused {
            "fetch" => builds.no_fetch = Some(why.clone()),
            _ => builds.no_install = Some(why.clone()),
        }
        let second = yardd.lane(HOSTS[1], builds, OLD);
        wait_until("the chief to be told", || !yardd.told().is_empty());
        wait_until("the first host to be back", || yardd.connected(HOSTS[0]));
        let seen = second.worker.connections.load(Ordering::SeqCst);
        wait_until("the second to try again, and again", || {
            second.worker.connections.load(Ordering::SeqCst) > seen + 2
        });

        assert!(!yardd.connected(HOSTS[1]), "it takes no jobs");
        let updates = HOSTS.map(|host| yardd.shared.helpers.update_of(host));
        assert_eq!(updates, [None, Some(HostUpdate::Failed)]);
        assert_eq!([first.installed(), second.installed()], [OLD, NEW]);
        let mut wanted = vec![
            request("previous", &id),
            request("fetch", &format!("{id}-fetch")),
        ];
        if refused == "install" {
            wanted.push(request("install", &format!("{id}-install")));
        }
        assert_eq!(second.fake.taken(), wanted, "nothing is asked twice");

        // yardd starts again, over the same store, and the host is still out.
        let helpers = crate::service::deploy::Helpers::default();
        helpers.set(yardd.own.helper.clone(), &OLD[..12], "ghs_x");
        let config = crate::config::testing::parse(&yardd.text, &yardd.dir).unwrap();
        let last = second.fake.helper.answer().unwrap();
        let tokens = Default::default();
        let (order, says) = helpers.refusing(&config, &yardd.store, &tokens, HOSTS[1], Some(&last));
        assert_eq!(order, None);
        assert!(says.unwrap().contains(&why));
        let told = yardd.told();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains(HOSTS[1]), "{}", told[0]);
        assert!(told[0].contains(&why), "{}", told[0]);
    }
}

#[test]
fn only_a_deploy_and_a_right_token_get_a_build_named() {
    let yardd = yardd("update-named", OLD, Host::on(NEW, Some(OLD)));
    // No deploy: refused as before, with nothing to install.
    let (reason, order) = yardd.refusal(RIGHT);
    assert!(reason.contains("upgrade the worker"), "{reason}");
    assert_eq!(order, None);

    let id = yardd.rolled_back();
    let (_, order) = yardd.refusal(RIGHT);
    let order = order.unwrap();
    assert_eq!((order.id, order.action), (id, OrderKind::Previous));
    assert_eq!(order.commit, OLD);
    assert_eq!(order.token, Some(LaneToken("ghs_x".to_string())));
    let wrong = "wrong-token-of-at-least-32-bytes";
    assert_eq!(yardd.refusal(wrong).1, None);
    assert_eq!(yardd.own.taken().len(), 1);
}

#[test]
fn the_review_worker_asks_no_helper() {
    let dir = temp_dir("update-review");
    let mut config = worker_config(&dir, "127.0.0.1:1", RIGHT);
    config.helper = quick(&dir);
    let fake = FakeHelper::start(&config.helper.dir, Host::on(NEW, Some(OLD)), |_| {});
    let mut worker = Worker::new(config).unwrap();
    worker.config.review = true;
    let order = UpdateOrder {
        id: "deploy-1-1".to_string(),
        action: OrderKind::Previous,
        commit: OLD.to_string(),
        token: None,
        review_left_out: false,
    };
    let answer = worker.update_call(1, &order);
    assert!(matches!(answer, Message::Error { .. }), "{answer:?}");
    assert_eq!(fake.taken(), []);
}

/// The `register` and `refused` of build 06549e074, the last before the
/// `update` call: such a worker is moved by hand (docs/design/worker.md, 9a,
/// "The first build with this").
#[test]
fn a_worker_from_before_the_update_call_is_never_connected_to_be_sent_one() {
    #[derive(serde::Deserialize)]
    #[serde(tag = "type", rename_all = "snake_case")]
    enum Before {
        Refused { reason: String },
    }
    let yardd = yardd("update-before", OLD, Host::on(NEW, Some(OLD)));
    let id = yardd.rolled_back();
    let mut stream = TcpStream::connect(&yardd.addr).unwrap();
    stream.set_read_timeout(Some(wait::bound())).unwrap();
    let register = serde_json::json!({
        "type": "register", "host": HOSTS[0], "token": RIGHT,
        "version": "0.1.0+06549e074d0b", "build": "06549e074d0b",
        "clones": "/c", "worktrees": "/w", "pinned": false,
        "scope": {}, "guards": [], "jobs": [],
    });
    writeln!(stream, "{register}").unwrap();
    let mut line = String::new();
    let mut reader = BufReader::new(stream);
    reader.read_line(&mut line).unwrap();

    // It reads the refusal, past the order it does not know, and logs what
    // to do; yardd then closes the link.
    assert!(line.contains(&id), "{line}");
    let Before::Refused { reason } = serde_json::from_str(&line).unwrap();
    assert!(reason.contains("upgrade the worker"), "{reason}");
    line.clear();
    assert_eq!(reader.read_line(&mut line).unwrap(), 0, "{line}");

    // So no `update` call can reach it: only yardd's own build is connected.
    let order = UpdateOrder {
        id,
        action: OrderKind::Fetch,
        commit: OLD.to_string(),
        token: None,
        review_left_out: false,
    };
    let sent = yardd
        .shared
        .helpers
        .ask_host(&yardd.shared.workers, HOSTS[0], &order);
    assert!(
        matches!(sent, Err(crate::ports::PortError::HostDown { .. })),
        "{sent:?}"
    );
}
