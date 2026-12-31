//! A role placed on a second machine, from the ordinary start path to its
//! `yard` commands (`docs/design/role-machines.md`, sections 1 to 3). The
//! machine is a thread at the far end of the link. The gate is on here only.
use super::*;
use crate::ports::clock::SystemClock;
use crate::ports::job_runner::JobRunner;
use crate::service::{LiveLanes, tokens::LaneTokens};
use crate::store::{Activation, ActivationState, NewPost, PostKind, RemoteRoles};
use crate::worker::protocol::{CallError, Message};
use crate::worker::read;
use std::path::Path;
use std::sync::Mutex;

const REMOTE: &str = "remote";
const UID: u32 = 12_001;
const RUNNER: &str = "/run/yard-role-flywheel/runner.sock";

/// What the second machine holds, whatever links to it come and go.
#[derive(Default)]
struct Target {
    /// Each launch: its key and the session's token.
    launches: Vec<(String, String)>,
    /// The route of each relay it was asked to open.
    relays: Vec<RelayRoute>,
    /// The worker's answer to opening a relay, when it refuses.
    refuses: Option<String>,
}

struct Placed {
    dir: crate::testing::TempDir,
    config: crate::config::Config,
    target: Arc<Mutex<Target>>,
}

/// One run of `yardd` and its link to the second machine.
struct Yardd {
    server: Server,
    store: Store,
    jobs: Box<dyn JobRunner>,
    link: Arc<Connection>,
}

fn placed() -> Placed {
    let dir = crate::testing::TempDir::new("relay", "placed");
    let charter = dir.join("charter.md");
    let may_decide = crate::config::testing::MAY_DECIDE;
    std::fs::write(
        &charter,
        format!("# Flywheel\n\nLand tickets.\n{may_decide}"),
    )
    .unwrap();
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let text = crate::config::testing::full("yard.db").replacen(
        "briefs = \"briefs\"",
        &format!("briefs = {:?}", briefs.display().to_string()),
        1,
    ) + &crate::config::testing::authority(dir.path())
        + &format!(
            "standup_chair = \"flywheel\"\n\n[roles.flywheel]\ncharter = {:?}\n\
             max_tokens_per_day = 100000000\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\n\
             [roles.flywheel.machines.{REMOTE}]\naccount = \"yard-role-flywheel\"\n\
             uid = {UID}\nrunner = \"{RUNNER}\"\npolicy_digest = \"{}\"\n\n\
             [hosts.{REMOTE}]\nlanes = 0\nbuilds = 0\n",
            charter.display().to_string(),
            "a".repeat(64),
        );
    let mut config = crate::config::testing::parse(&text, &dir).unwrap();
    config.status.every_hours = 0;
    config.jobs.state = dir.join("jobs");
    config.identity.enforce = Enforce::On;
    config.remote_roles = RemoteRoles::ON;
    Placed {
        dir,
        config,
        target: Default::default(),
    }
}

impl Placed {
    /// `yardd` started on what the disk holds, linked to the machine.
    fn yardd(&self) -> Yardd {
        let mut server = crate::service::server::tests::quiet_server();
        server.config = self.config.clone().into();
        server.clock = Arc::new(SystemClock);
        let (link, far) = connection(REMOTE);
        assert!(server.shared.workers.insert(link.clone()));
        let (target, answers) = (self.target.clone(), link.clone());
        std::thread::spawn(move || serve(&target, &answers, far));
        let jobs = LiveLanes {
            config: self.config.clone().into(),
            yard: "no-such-yard".into(),
            workers: server.shared.workers.clone(),
            tokens: Default::default(),
            lane_tokens: LaneTokens::default(),
        }
        .activation_jobs()
        .unwrap();
        let store = Store::open_configured(&self.config, server.clock.clone()).unwrap();
        Yardd {
            server,
            store,
            jobs,
            link,
        }
    }

    fn launches(&self) -> Vec<(String, String)> {
        self.target.lock().unwrap().launches.clone()
    }

    /// The state directory of the job `key` on `yardd`'s own machine has no
    /// supervisor's record: nothing ran here.
    fn nothing_ran_here(&self, key: &str) {
        let dir = self.dir.join("jobs").join(key);
        for record in ["pid", "started", "exit", "transcript"] {
            assert!(!dir.join(record).exists(), "{record} on yardd's machine");
        }
    }
}

/// The far end of one link: its worker and the role's account runner.
fn serve(target: &Mutex<Target>, link: &Connection, far: TcpStream) {
    let mut reader = BufReader::new(far);
    let mut open = Vec::new();
    let refuse = |id, reason: &str| {
        let error = CallError {
            kind: "failed".into(),
            message: reason.into(),
            wait_secs: None,
        };
        link.receive(Message::Error { id, error });
    };
    while let Ok(Some(message)) = read(&mut reader) {
        let mut target = target.lock().unwrap();
        let (id, ok) = match message {
            Message::OpenRoleRelay { id, route } => {
                if let Some(reason) = &target.refuses {
                    refuse(id, reason);
                    continue;
                }
                open.push(route.key.clone());
                target.relays.push(*route);
                (id, serde_json::json!({"url": "unix:///state/cli.sock"}))
            }
            Message::RoleCall { id, call, .. } => match *call {
                Message::Tool { .. } => (
                    id,
                    serde_json::json!({"found": true, "signed_in": true, "version": "1.0"}),
                ),
                Message::RoleInventory { key, .. } => {
                    let runs = target.launches.iter().any(|(launched, _)| *launched == key);
                    let found = serde_json::json!({"key": key, "state": "running"});
                    (id, if runs { found } else { serde_json::Value::Null })
                }
                Message::RoleLaunch { key, order, .. } => {
                    if !open.contains(&key) {
                        refuse(id, "launched before its relay was open");
                        continue;
                    }
                    let token = order.token.map(|token| token.0);
                    target
                        .launches
                        .push((key.clone(), token.unwrap_or_default()));
                    link.receive(Message::Started {
                        id,
                        key: key.clone(),
                        handle: key,
                        tools: None,
                        nonce: None,
                        head: None,
                    });
                    continue;
                }
                Message::Tokens { .. } => (id, serde_json::json!(12)),
                _ => (id, serde_json::Value::Null),
            },
            _ => continue,
        };
        link.receive(Message::Reply { id, ok });
    }
}

impl Yardd {
    /// The role placed on the second machine, with a post for it to answer.
    fn place(&self) -> Activation {
        self.store
            .set_role_host(&crate::service::actor::Actor::Owner, "flywheel", REMOTE)
            .unwrap();
        self.store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: Some("flywheel".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "hello".into(),
            })
            .unwrap();
        self.row()
    }

    fn tick(&self, config: &crate::config::Config) {
        crate::activations::tick(&self.store, config, &*self.jobs).unwrap();
    }

    fn row(&self) -> Activation {
        let id = crate::store::testing::value(&self.store, "SELECT max(id) FROM activations", []);
        self.store.activation(id).unwrap()
    }

    /// `yard status` over the relay of `route`, from a process of `uid`.
    fn status(&self, route: &RelayRoute, uid: u32, token: &str) -> Response {
        let request = RelayCommand {
            route: route.clone(),
            peer_uid: uid,
            request: serde_json::to_string(&Request {
                command: status(),
                stdin: String::new(),
                token: Some(token.into()),
            })
            .unwrap(),
        };
        let answer = self.server.answer_relay(REMOTE, &self.link, &request).0;
        serde_json::from_str(&answer).unwrap()
    }
}

#[test]
fn a_placed_role_starts_once_there_and_its_relay_returns_after_a_restart() {
    let mut placed = placed();
    let yardd = placed.yardd();
    yardd.place();
    yardd.tick(&placed.config);

    let row = yardd.row();
    assert_eq!(row.state, ActivationState::Running, "{:?}", row.held);
    let [(key, token)] = placed.launches().try_into().unwrap();
    assert_eq!(key, row.job_key());
    let route = placed.target.lock().unwrap().relays[0].clone();
    assert_eq!(
        (route.host.as_str(), route.uid, route.account.as_str()),
        (REMOTE, UID, "yard-role-flywheel")
    );
    assert_eq!((route.runner.as_str(), &route.key), (RUNNER, &key));
    let answer = yardd.status(&route, UID, &token);
    assert!(matches!(answer, Response::Ok(_)), "{answer:?}");
    let answer = yardd.status(&route, UID + 1, &token);
    assert!(matches!(&answer, Response::Error(e) if e.to_string() == "unauthorized"));

    // The link and yardd both go; the machine keeps its job.
    yardd.link.close();
    drop(yardd);
    placed.target.lock().unwrap().relays.clear();
    let yardd = placed.yardd();
    yardd.tick(&placed.config);
    assert_eq!(yardd.row().id, row.id);
    assert_eq!(yardd.row().state, ActivationState::Running);
    assert_eq!(placed.launches(), [(key.clone(), token.clone())]);
    assert_eq!(
        placed.target.lock().unwrap().relays,
        std::slice::from_ref(&route)
    );
    let answer = yardd.status(&route, UID, &token);
    assert!(matches!(answer, Response::Ok(_)), "{answer:?}");
    placed.nothing_ran_here(&key);

    // A changed mapping sends the running job nowhere else.
    yardd.link.close();
    drop(yardd);
    placed.target.lock().unwrap().relays.clear();
    let machines = &mut placed.config.roles.as_mut().unwrap();
    let mapping = &mut machines.get_mut("flywheel").unwrap().machines;
    mapping.get_mut(REMOTE).unwrap().uid += 1;
    let yardd = placed.yardd();
    yardd.tick(&placed.config);
    assert_eq!(placed.launches().len(), 1);
    assert_eq!(placed.target.lock().unwrap().relays, [route]);
}

#[test]
fn a_placed_start_that_cannot_agree_on_a_route_is_held_with_the_reason() {
    type Break = fn(&mut Placed, &Yardd, &Activation);
    let cases: [(Break, &str); 4] = [
        (
            |placed, _, _| {
                let roles = placed.config.roles.as_mut().unwrap();
                roles.get_mut("flywheel").unwrap().machines.clear();
            },
            "role flywheel has no account mapping for host remote",
        ),
        (
            |placed, _, _| placed.config.identity.enforce = Enforce::Off,
            "role flywheel cannot run on host remote while identity enforcement is off",
        ),
        (
            |placed, _, _| {
                placed.target.lock().unwrap().refuses =
                    Some("role runner peer uid differs from the mapping".into());
            },
            "role runner peer uid differs from the mapping",
        ),
        (
            |placed, yardd, row| {
                let mapping = placed.config.role_mapping("flywheel", REMOTE).unwrap();
                yardd
                    .store
                    .bind_role_route(row, &mapping, &placed.config.service.host)
                    .unwrap();
                let roles = placed.config.roles.as_mut().unwrap();
                let machines = &mut roles.get_mut("flywheel").unwrap().machines;
                machines.get_mut(REMOTE).unwrap().uid += 1;
            },
            "the account mapping of role flywheel for host remote changed",
        ),
    ];
    for (break_it, reason) in cases {
        let mut placed = placed();
        let yardd = placed.yardd();
        let row = yardd.place();
        break_it(&mut placed, &yardd, &row);
        yardd.link.close();
        drop(yardd);
        let yardd = placed.yardd();
        yardd.tick(&placed.config);
        let row = yardd.row();
        assert_eq!(row.state, ActivationState::Queued, "{reason}");
        let held = row.held.clone().unwrap_or_default();
        assert!(held.contains(reason), "{held:?} is not {reason:?}");
        assert_eq!(placed.launches(), [], "{reason}");
        placed.nothing_ran_here(&row.job_key());
    }
}
