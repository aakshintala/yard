//! A role placed on a second machine, from the ordinary start path to its
//! `yard` commands (`docs/design/role-machines.md`, sections 1 to 3). The
//! machine is the role's own account runner, reached over the link through a
//! thread that stands for its worker, whose mapping file only root can write.
use super::*;
use crate::ports::clock::SystemClock;
use crate::ports::job_runner::JobRunner;
use crate::service::{LiveLanes, tokens::LaneTokens};
use crate::store::{Activation, ActivationState, EndReason, NewPost, PostKind};
use crate::testing::wait;
use crate::worker::WorkerConfig;
use crate::worker::protocol::{CallError, Message};
use crate::worker::read;
use crate::worker::runner::{RoleRunner, TargetAccount};
use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::sync::Mutex;

const REMOTE: &str = "remote";
/// Said only in the thread's first post.
const CODE: &str = "amber-kite";
/// The digest of the policy [`install`] writes.
const DIGEST: &str = "c411e8024178806693adfbb904083d854ee6fdff1bd412919f6a6b24527781ab";

/// The account's uid there: the test's own, since its runner is in-process.
fn uid() -> u32 {
    // SAFETY: geteuid cannot fail.
    unsafe { libc::geteuid() }
}

/// What the second machine's worker saw, whatever links to it come and go.
#[derive(Default)]
struct Target {
    /// Each launch: its key and the job's token.
    launches: Vec<(String, String)>,
    /// The route of each relay opened.
    relays: Vec<RelayRoute>,
    /// The worker's answer to opening a relay, when it refuses.
    refuses: Option<String>,
}

struct Placed {
    config: crate::config::Config,
    /// The account's runner on the second machine.
    runner: String,
    account: WorkerConfig,
    /// Dropped last: it stops the runner.
    dir: crate::worker::tests::TempDir,
    target: Arc<Mutex<Target>>,
}

/// One run of `yardd` and its link to the second machine.
struct Yardd {
    server: Arc<Server>,
    store: Store,
    jobs: Box<dyn JobRunner>,
    link: Arc<Connection>,
}

/// The account's runner on the second machine, its policy and its harness,
/// all in `dir`. Returns the runner's settings.
fn install(dir: &Path) -> WorkerConfig {
    let policy = dir.join("policy");
    let bundle = policy.join(DIGEST);
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("settings.json"), "{}").unwrap();
    std::fs::write(bundle.join("system.md"), "charter").unwrap();
    // A job runs until `stop-<name>` is there. Each time `ask-<name>` is, it
    // runs `yard status` and writes what came of it. A helper's prompt says
    // its name; the other job is `session`.
    let harness = dir.join("harness");
    let script = format!(
        r#"#!/bin/sh
case "$*" in
  *model-a-watch*)
    printf '%s\n' '{{"type":"result","subtype":"success","is_error":false,"session_id":"u","result":"surveyor answered"}}'
    exit 0;;
esac
IFS= read -r prompt
printf '%s\n' '{{"type":"system","subtype":"init","session_id":"s"}}'
at={dir:?}
case "$prompt" in
  *"I am helper-plain"*) name=helper-plain;;
  *"I am helper-kept"*) name=helper-kept;;
  *) name=session;;
esac
env > "$at/env-$name"
while [ -d "$at" ] && [ ! -e "$at/stop-$name" ]; do
  if [ -e "$at/post-$name" ]; then
    said=$(cat "$at/post-$name"); rm "$at/post-$name"
    {{ {yard:?} post --from flywheel --kind post --reply-to "$said" --text "from the second machine"; echo "exit $?"; }} > "$at/part-$name" 2>&1
    mv "$at/part-$name" "$at/posted-$name"
  fi
  if [ -e "$at/ask-$name" ]; then
    rm "$at/ask-$name"
    {{ pwd; {yard:?} status; echo "exit $?"; }} > "$at/part-$name" 2>&1
    mv "$at/part-$name" "$at/answer-$name"
  fi
  sleep 0.05
done
"#,
        yard = crate::testing::yard_binary(),
    );
    std::fs::write(&harness, script).unwrap();
    std::fs::set_permissions(&harness, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = crate::worker::tests::worker_config(dir, "unused", "worker-secret");
    config.role = Some(RoleRunner {
        uid: uid(),
        store: dir.join("no-store"),
        app_keys: Vec::new(),
        worker_tokens: Vec::new(),
        target: Some(TargetAccount {
            name: "flywheel".into(),
            account: "yard-role-flywheel".into(),
            home: dir.to_path_buf(),
            policy,
            protected: Vec::new(),
            activation_check: Vec::new(),
            policy_owner: Some(uid()),
        }),
    });
    std::fs::create_dir_all(&config.state).unwrap();
    crate::worker::tests::runner_for(&config);
    config
}

fn placed() -> Placed {
    let dir = crate::worker::tests::temp_dir("placed");
    let account = install(&dir);
    let runner = account.runner.display().to_string();
    let charter = dir.join("charter.md");
    let may_decide = crate::config::testing::MAY_DECIDE;
    std::fs::write(
        &charter,
        format!("# Flywheel\n\nLand tickets.\n{may_decide}"),
    )
    .unwrap();
    let briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let watch = dir.join("surveyor.md");
    std::fs::write(&watch, format!("# Surveyor\n\nWatch hosts.\n{may_decide}")).unwrap();
    let text = crate::config::testing::full("yard.db").replacen(
        "briefs = \"briefs\"",
        &format!("briefs = {:?}", briefs.display().to_string()),
        1,
    ) + &crate::config::testing::authority(&dir)
        + &format!(
            "standup_chair = \"flywheel\"\n\n[roles.flywheel]\ncharter = {:?}\n\
             max_tokens_per_day = 100000000\n\
             model = {{ model = \"model-a\", effort = \"medium\", family = \"family-a\" }}\n\n\
             [roles.flywheel.machines.{REMOTE}]\naccount = \"yard-role-flywheel\"\n\
             uid = {}\nrunner = {runner:?}\npolicy_digest = \"{DIGEST}\"\n\n\
             [hosts.{REMOTE}]\nlanes = 0\nbuilds = 0\n\n\
             [roles.surveyor]\ncharter = {:?}\nmax_tokens_per_day = 100000000\n\
             model = {{ model = \"model-a-watch\", effort = \"medium\", family = \"family-a\" }}\n",
            charter.display().to_string(),
            uid(),
            watch.display().to_string(),
        );
    let claude = "[harness.claude]\nprogram = \"claude\"\n";
    assert!(text.contains(claude), "the sample harness table moved");
    let program = format!("[harness.claude]\nprogram = {:?}\n", dir.join("harness"));
    let text = text.replacen(claude, &program, 1);
    let mut config = crate::config::testing::parse(&text, &dir).unwrap();
    config.status.every_hours = 0;
    config.jobs.state = dir.join("jobs");
    config.identity.enforce = Enforce::On;
    // A job on yardd's own host starts only with an address for its `yard`.
    config.client.url = Some("http://127.0.0.1:9".into());
    Placed {
        config,
        runner,
        account,
        dir,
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
        let server = Arc::new(server);
        let worker = Worker {
            target: self.target.clone(),
            runner: self.runner.clone(),
            link: link.clone(),
            yardd: server.clone(),
            commands: Default::default(),
            open: Default::default(),
        };
        std::thread::spawn(move || Arc::new(worker).serve(far));
        let jobs = LiveLanes {
            config: self.config.clone().into(),
            yard: crate::testing::yard_binary(),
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

    /// What the running job `name` got from its own `yard status`: the
    /// folder it runs in and the whole answer.
    fn ask(&self, name: &str) -> (std::path::PathBuf, String) {
        let answer = self.dir.join(format!("answer-{name}"));
        std::fs::write(self.dir.join(format!("ask-{name}")), "").unwrap();
        wait::wait_until(&format!("the answer to {name}"), || answer.exists());
        let text = std::fs::read_to_string(&answer).unwrap();
        std::fs::remove_file(&answer).unwrap();
        let (folder, answer) = text.split_once('\n').unwrap();
        (folder.into(), answer.into())
    }

    /// The running job `name` runs `yard status` over its relay.
    fn reaches_yardd(&self, name: &str) {
        let (_, answer) = self.ask(name);
        assert!(answer.ends_with("exit 0\n"), "{name}: {answer}");
    }

    /// What `row`'s job on `yardd`'s own machine was told.
    fn brief(&self, row: &Activation) -> String {
        let log = self
            .dir
            .join("jobs")
            .join(row.job_key())
            .join("events.jsonl");
        std::fs::read_to_string(log).unwrap_or_default()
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

/// The far end of one link: the second machine's worker. It passes each call
/// to the account's runner, and each relay's commands back to `yardd`.
struct Worker {
    target: Arc<Mutex<Target>>,
    runner: String,
    link: Arc<Connection>,
    yardd: Arc<Server>,
    /// The relay each command `yardd` has not answered came from, and its
    /// number there.
    commands: Mutex<HashMap<u64, (UnixStream, u64)>>,
    /// The relays open now, by job key, with the runner's answer to each.
    open: Mutex<HashMap<String, (UnixStream, serde_json::Value)>>,
}

impl Worker {
    fn serve(self: Arc<Self>, far: TcpStream) {
        let mut reader = BufReader::new(far);
        while let Ok(Some(message)) = read(&mut reader) {
            let answer = match message {
                Message::RoleCommandReply { id, response } => {
                    let (mut relay, id) = self.commands.lock().unwrap().remove(&id).unwrap();
                    let reply = Message::RoleCommandReply { id, response };
                    let _ = relay.write_all(reply.line().as_bytes());
                    continue;
                }
                Message::OpenRoleRelay { id, route } => {
                    let known = self
                        .open
                        .lock()
                        .unwrap()
                        .get(&route.key)
                        .map(|(_, ok)| ok.clone());
                    if let Some(ok) = known {
                        Message::Reply { id, ok }
                    } else if let Some(reason) = &self.target.lock().unwrap().refuses {
                        refusal(id, reason)
                    } else {
                        let key = route.key.clone();
                        self.target.lock().unwrap().relays.push(*route.clone());
                        let (relay, answer) = self.ask(id, &Message::OpenRoleRelay { id, route });
                        if let Message::Reply { ok, .. } = &answer {
                            let stream = relay.get_ref().try_clone().unwrap();
                            let entry = (stream, ok.clone());
                            self.open.lock().unwrap().insert(key.clone(), entry);
                            let worker = self.clone();
                            std::thread::spawn(move || worker.relay(&key, relay));
                        }
                        answer
                    }
                }
                // No sign-in to look for: the harness is a script.
                Message::RoleCall { id, call, .. } if matches!(*call, Message::Tool { .. }) => {
                    let ok = serde_json::json!({
                        "found": true, "signed_in": true, "version": "1.0"
                    });
                    Message::Reply { id, ok }
                }
                Message::RoleCall { id, route, call } => {
                    let launch = match &*call {
                        Message::RoleLaunch { key, order, .. } => {
                            let token = order.token.clone().map(|token| token.0);
                            Some((key.clone(), token.unwrap_or_default()))
                        }
                        _ => None,
                    };
                    if launch
                        .as_ref()
                        .is_some_and(|(key, _)| !self.open.lock().unwrap().contains_key(key))
                    {
                        refusal(id, "launched before its relay was open")
                    } else {
                        let (_, answer) = self.ask(id, &Message::RoleCall { id, route, call });
                        if matches!(answer, Message::Started { .. }) {
                            self.target.lock().unwrap().launches.extend(launch);
                        }
                        answer
                    }
                }
                _ => continue,
            };
            self.link.receive(answer);
        }
        // A lost link takes its relays with it.
        for (relay, _) in self.open.lock().unwrap().values() {
            let _ = relay.shutdown(std::net::Shutdown::Both);
        }
    }

    /// The runner's answer to `message`, numbered `id`, on a new connection.
    fn ask(&self, id: u64, message: &Message) -> (BufReader<UnixStream>, Message) {
        let mut runner = BufReader::new(UnixStream::connect(&self.runner).unwrap());
        let _ = runner.get_mut().write_all(message.line().as_bytes());
        loop {
            match read(&mut runner) {
                Ok(Some(answer)) if answer.id() == Some(id) => return (runner, answer),
                Ok(Some(_)) => {}
                _ => return (runner, refusal(id, "the runner closed the connection")),
            }
        }
    }

    /// Pass the commands of one relay to `yardd`, which answers each over the
    /// link, until the runner or the link closes it.
    fn relay(&self, key: &str, mut relay: BufReader<UnixStream>) {
        while let Ok(Some(message)) = read(&mut relay) {
            let Message::RoleCommand { id, command } = message else {
                continue;
            };
            let number = {
                let mut commands = self.commands.lock().unwrap();
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                commands.insert(number, (relay.get_ref().try_clone().unwrap(), id));
                number
            };
            let (response, _) = self.yardd.answer_relay(REMOTE, &self.link, &command);
            let id = number;
            let _ = self.link.send(&Message::RoleCommandReply { id, response });
        }
        self.open.lock().unwrap().remove(key);
    }
}

fn refusal(id: u64, reason: &str) -> Message {
    let error = CallError {
        kind: "failed".into(),
        message: reason.into(),
        wait_secs: None,
    };
    Message::Error { id, error }
}

impl Yardd {
    /// A post to `surveyor`, which has no host set and no account, runs it on
    /// `yardd`'s own machine, to its answer.
    fn runs_as_before(&self, placed: &Placed) {
        // The shared account is a role's own only with enforcement off.
        let mut config = placed.config.clone();
        config.identity.enforce = Enforce::Off;
        let remote = placed.launches().len();
        let post = self
            .store
            .new_post(&NewPost {
                sender: "owner".into(),
                addressee: Some("surveyor".into()),
                kind: PostKind::Post,
                ticket: None,
                reply_to: None,
                body: "report on the hosts".into(),
            })
            .unwrap();
        self.tick(&config);
        let sql = "SELECT max(id) FROM activations WHERE subject_kind = 'post' AND subject_id = ?1";
        let subject = [post.id.to_string()];
        let id: i64 = crate::store::testing::value(&self.store, sql, subject);
        wait::wait_until("surveyor's end", || {
            self.tick(&config);
            self.store.activation(id).unwrap().state == ActivationState::Ended
        });
        let row = self.store.activation(id).unwrap();
        let said = std::fs::read_to_string(row.log.as_ref().unwrap()).unwrap();
        assert!(said.contains("surveyor answered"), "{row:?}: {said}");
        // It ran and ended of itself; the script answers no post.
        assert_eq!(row.end_reason, Some(EndReason::Unsettled), "{row:?}");
        let brief = placed.brief(&row);
        assert!(brief.contains("report on the hosts"), "{brief}");
        let host = self.store.activation_placement(id).unwrap().host;
        assert_eq!(host, placed.config.service.host);
        assert_eq!(placed.launches().len(), remote);
    }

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
                body: format!("hello, the code word is {CODE}"),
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
    let kept = placed.account.role.as_ref().unwrap();
    let kept = kept.target.as_ref().unwrap().home.join(".config/yard");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(
        kept.join("harness.env"),
        "OTHER_NAME=other\nCLAUDE_CODE_OAUTH_TOKEN=first-made-up\nYARD_CLAUDE_SIGN_IN_MADE=2027-01-01\n",
    )
    .unwrap();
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
        (REMOTE, uid(), "yard-role-flywheel")
    );
    assert_eq!((&route.runner, &route.key), (&placed.runner, &key));
    placed.reaches_yardd("session");
    // The session has the account's kept sign-in and nothing else of its file.
    let env = std::fs::read_to_string(placed.dir.join("env-session")).unwrap();
    let has = |name: &str| env.lines().any(|line| line.starts_with(name));
    assert!(has("CLAUDE_CODE_OAUTH_TOKEN=first-made-up"));
    assert!(!has("OTHER_NAME=") && !has("YARD_CLAUDE_SIGN_IN_MADE="));
    let answer = yardd.status(&route, uid() + 1, &token);
    assert!(matches!(&answer, Response::Error(e) if e.to_string() == "unauthorized"));

    // The account's runner restarts; yardd and the link stay.
    crate::worker::tests::restart_runner(&placed.account);
    wait::wait_until("the relay on the new runner", || {
        yardd.tick(&placed.config);
        placed.target.lock().unwrap().relays.len() > 1
    });
    placed.reaches_yardd("session");
    assert_eq!(yardd.row().state, ActivationState::Running);
    assert_eq!(placed.launches().len(), 1);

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
    placed.reaches_yardd("session");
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

/// A plain helper of a placed activation runs on the role's machine, in its
/// account's folder, with a relay and a token of its own; a kept one's relay
/// comes back after the activation is over.
#[test]
fn a_placed_roles_helpers_run_there_and_reach_yardd_over_their_own_relays() {
    let placed = placed();
    let yardd = placed.yardd();
    yardd.place();
    yardd.tick(&placed.config);
    let row = yardd.row();
    assert_eq!(row.state, ActivationState::Running, "{:?}", row.held);
    let session = placed.launches().remove(0).1;

    let store = Store::open_configured(&placed.config, yardd.server.clock.clone())
        .unwrap()
        .with_activation(row.id, "flywheel");
    let [plain, kept] = [false, true].map(|keep| {
        crate::activations::run_helper(
            &store,
            &placed.config,
            &*yardd.jobs,
            "model-a",
            if keep {
                "I am helper-kept"
            } else {
                "I am helper-plain"
            },
            None,
            keep,
        )
        .unwrap()
    });
    let folder = placed.dir.join("session").canonicalize().unwrap();
    for (helper, name) in [(&plain, "helper-plain"), (&kept, "helper-kept")] {
        let (ran_in, answer) = placed.ask(name);
        assert_eq!(ran_in, folder);
        assert!(answer.ends_with("exit 0\n"), "{answer}");
        placed.nothing_ran_here(&helper.key);
    }
    // Its relay takes no other job's token.
    let route = placed.target.lock().unwrap().relays[1].clone();
    assert_eq!(route.key, plain.key);
    let answer = yardd.status(&route, uid(), &session);
    assert!(matches!(&answer, Response::Error(e) if e.to_string() == "unauthorized"));

    yardd.link.close();
    drop(yardd);
    let yardd = placed.yardd();
    yardd.tick(&placed.config);
    placed.reaches_yardd("helper-plain");
    placed.reaches_yardd("helper-kept");

    std::fs::write(placed.dir.join("stop-session"), "").unwrap();
    wait::wait_until("the activation to end", || {
        yardd.tick(&placed.config);
        yardd.store.activation(row.id).unwrap().state != ActivationState::Running
    });
    yardd.link.close();
    drop(yardd);
    let yardd = placed.yardd();
    yardd.tick(&placed.config);
    placed.reaches_yardd("helper-kept");
}

/// The two-machine journey over the fake link; `tests/two_machines.rs` runs
/// it on real ones.
#[test]
fn a_placed_thread_survives_a_disconnect_stops_and_moves_fresh_with_its_record() {
    let placed = placed();
    let here = placed.config.service.host.clone();
    let yardd = placed.yardd();
    let owner = crate::service::actor::Actor::Owner;
    let local = |yardd: &Yardd| yardd.store.role_default_host("surveyor").unwrap();
    let local_before = local(&yardd);
    yardd.runs_as_before(&placed);

    yardd.place();
    yardd.tick(&placed.config);
    let first = yardd.row();
    assert_eq!(first.state, ActivationState::Running, "{:?}", first.held);
    let root: i64 = crate::store::testing::value(
        &yardd.store,
        "SELECT min(id) FROM posts WHERE body LIKE 'hello%'",
        [],
    );
    std::fs::write(placed.dir.join("post-session"), root.to_string()).unwrap();
    let posted = placed.dir.join("posted-session");
    wait::wait_until("the post", || posted.exists());
    let said = std::fs::read_to_string(&posted).unwrap();
    assert!(said.ends_with("exit 0\n"), "{said}");
    let old_file = placed.dir.join("session").join("notes");
    std::fs::write(&old_file, "kept").unwrap();

    yardd.link.close();
    drop(yardd);
    let yardd = placed.yardd();
    yardd.tick(&placed.config);
    assert_eq!(yardd.row().id, first.id);
    placed.reaches_yardd("session");

    yardd.store.stop_activation(first.id).unwrap();
    wait::wait_until("the stop", || {
        yardd.tick(&placed.config);
        yardd.store.activation(first.id).unwrap().state == ActivationState::Ended
    });

    let subject = crate::store::Subject::parse(&format!("topic:{root}")).unwrap();
    let ask = crate::store::MoveAsk {
        role: "flywheel",
        subject,
        host: &here,
        abandon_lost: false,
        confirm: true,
    };
    yardd.store.move_role(&owner, &ask).unwrap();
    yardd.tick(&placed.config);
    assert!(yardd.store.pending_role_moves().unwrap().is_empty());
    yardd
        .store
        .new_post(&NewPost {
            sender: "owner".into(),
            addressee: Some("flywheel".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to: Some(root),
            body: "again".into(),
        })
        .unwrap();
    yardd.tick(&placed.config);
    let next = yardd.row();
    assert_ne!(next.id, first.id);
    assert!(!next.resumed, "{next:?}");
    assert_eq!(placed.launches().len(), 1, "{:?}", next.held);
    // Its brief carries what only the thread said.
    wait::wait_until("the fresh brief", || placed.brief(&next).contains(CODE));
    let brief = placed.brief(&next);
    assert!(brief.contains("from the second machine"), "{brief}");

    let bodies: Vec<_> = yardd.store.topic(root).unwrap().replies;
    assert!(bodies.iter().any(|p| p.body == "from the second machine"));
    assert_eq!(std::fs::read_to_string(&old_file).unwrap(), "kept");
    assert_eq!(local(&yardd), local_before);
    yardd.runs_as_before(&placed);
    std::fs::write(placed.dir.join("stop-session"), "").unwrap();
    wait::wait_until("the local stop", || {
        yardd.tick(&placed.config);
        yardd.store.activation(next.id).unwrap().state == ActivationState::Ended
    });
}

/// role-machines.md section 1, over a real link: new work passes over a
/// machine that is gone, is asked about on the next and launched there; its
/// thread stays while that is full, and other new work waits.
#[test]
fn a_listed_role_starts_on_the_machine_that_answers_and_its_thread_stays() {
    use crate::activations::host_fit::HostNow;
    let mut placed = placed();
    let here = placed.config.service.host.clone();
    let machine = placed.config.hosts[REMOTE].clone();
    placed.config.hosts.insert("gone".into(), machine);
    let roles = placed.config.roles.as_mut().unwrap();
    let role = roles.get_mut("flywheel").unwrap();
    let mapping = role.machines[REMOTE].clone();
    role.machines.insert("gone".into(), mapping);
    role.hosts = Some(vec!["gone".into(), REMOTE.into(), here.clone()]);
    let yardd = placed.yardd();
    let full = std::cell::Cell::new(false);
    let tick = || {
        let facts = |host: &str| {
            let now = HostNow {
                connected: host != "gone",
                unread: false,
                memory: full.get().then(|| "low memory".to_string()),
                down_since: None,
            };
            (now, None)
        };
        crate::activations::tick_on(&yardd.store, &placed.config, &*yardd.jobs, &facts).unwrap();
    };
    let post = |reply_to: Option<i64>| {
        let new = NewPost {
            sender: "owner".into(),
            addressee: reply_to.is_none().then(|| "flywheel".into()),
            kind: PostKind::Post,
            ticket: None,
            reply_to,
            body: "hello".into(),
        };
        (yardd.store.new_post(&new).unwrap().id, yardd.row())
    };
    let host = |id| yardd.store.placed(id).unwrap().map(|placed| placed.host);

    let (root, first) = post(None);
    assert_eq!(host(first.id), None);
    tick();
    assert_eq!(
        yardd.row().state,
        ActivationState::Running,
        "{:?}",
        yardd.row().held
    );
    assert_eq!(host(first.id).as_deref(), Some(REMOTE));
    assert_eq!(placed.launches()[0].0, first.job_key());
    placed.reaches_yardd("session");
    let answer = NewPost {
        sender: "flywheel".into(),
        addressee: None,
        kind: PostKind::Post,
        ticket: None,
        reply_to: Some(root),
        body: "done".into(),
    };
    yardd.store.new_post(&answer).unwrap();
    let stop = placed.dir.join("stop-session");
    std::fs::write(&stop, "").unwrap();
    wait::wait_until("the end", || {
        tick();
        yardd.store.activation(first.id).unwrap().state == ActivationState::Ended
    });
    std::fs::remove_file(&stop).unwrap();

    full.set(true);
    let (_, back) = post(Some(root));
    assert_ne!(back.id, first.id);
    let (_, new) = post(None);
    tick();
    let back = yardd.store.activation(back.id).unwrap();
    assert_eq!(back.state, ActivationState::Running, "{:?}", back.held);
    assert_eq!(host(back.id).as_deref(), Some(REMOTE));
    assert_eq!(host(new.id), None);
    let why = format!(
        "waits for a machine: gone: it is not connected; {REMOTE}: low memory; {here}: low memory"
    );
    assert_eq!(yardd.row().held, Some(why));
    assert_eq!(placed.launches().len(), 2);
    placed.nothing_ran_here(&new.job_key());
}
