//! A role's sessions and plain helpers as `yardd` runs them in the role's
//! account (`docs/design/roles.md`, section 7): `RoleRouter` in front of a
//! real role runner on its socket. The account is the test's own user.
//!
//! Edit it for: where a role's job runs, or what its runner is asked.

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;

use super::role::{Serving, own_uid, role_config};
use super::*;
use crate::ports::job_runner::live::{Harnesses, LiveConfig};
use crate::ports::job_runner::role::{RoleAccount, RoleRouter};
use crate::ports::job_runner::{ActivationJob, JobHandle, JobRunner, JobSpec, JobState};

mod recovery;

#[test]
fn remote_calls_keep_the_saved_route_and_launch_only_once() {
    use crate::ports::job_runner::remote::{Connection, Workers};
    use crate::ports::job_runner::role::RemoteRole;
    use crate::worker::protocol::RelayRoute;
    let hosts = Hosts::new("remote-role-route");
    let mut jobs = hosts.router();
    let workers = Arc::new(Workers::default());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let remote = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    remote.set_read_timeout(Some(wait::bound())).unwrap();
    let (writer, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("remote", writer));
    workers.insert(connection.clone());
    let route = RelayRoute {
        role: "surveyor".into(),
        activation: 1,
        key: SESSION.into(),
        host: "remote".into(),
        generation: 1,
        uid: own_uid(),
        account: "yard-role-surveyor".into(),
        runner: "configured-role.sock".into(),
        mapping_revision: "mapping-1".into(),
    };
    jobs.route_to(
        SESSION,
        Some(RemoteRole {
            route: route.clone(),
            policy_digest: "a".repeat(64),
        }),
    );
    jobs.workers = Some(workers);
    let expected = route.clone();
    let responses = connection.clone();
    let fake = std::thread::spawn(move || {
        let mut reader = BufReader::new(remote);
        let mut launched = false;
        let mut launches = 0;
        // Preflight, ready, start/find/retry, message, usage, result and
        // session operations.
        for _ in 0..12 {
            let Message::RoleCall { id, route, call } = read(&mut reader).unwrap().unwrap() else {
                panic!("not a role call")
            };
            assert_eq!(*route, expected);
            let ok = match *call {
                Message::Tool { program, .. } => {
                    assert_eq!(program, "claude");
                    serde_json::json!({"found": true, "signed_in": false, "version": "1.0"})
                }
                Message::RoleInventory { .. } => match launched {
                    true => serde_json::json!({"key": SESSION, "state": "running"}),
                    false => serde_json::Value::Null,
                },
                Message::RoleLaunch {
                    role,
                    policy_digest,
                    order,
                    ..
                } => {
                    assert!(
                        order.worktree.as_os_str().is_empty(),
                        "activation must use the target's own folder"
                    );
                    assert!(
                        order.policy.is_none(),
                        "service-side policy paths must not cross machines"
                    );
                    assert!(
                        order
                            .env
                            .contains(&("YARD_SLOT_JOB".to_string(), SESSION.to_string())),
                        "the session's own `slot run` names it"
                    );
                    assert!(order.env.iter().all(|(name, _)| name != "YARD_JOB"));
                    assert_eq!(role, "surveyor");
                    assert_eq!(policy_digest, "a".repeat(64));
                    launched = true;
                    launches += 1;
                    responses.receive(Message::Started {
                        id,
                        key: SESSION.into(),
                        handle: SESSION.into(),
                        tools: None,
                        nonce: None,
                        head: None,
                    });
                    continue;
                }
                Message::Send { text, .. } => {
                    assert_eq!(
                        serde_json::from_str::<(i64, String)>(&text).unwrap(),
                        (41, "hello".into())
                    );
                    serde_json::json!("sent")
                }
                Message::Tokens { .. } => serde_json::json!(12),
                Message::Result { .. } => serde_json::Value::Null,
                Message::Session { .. } => {
                    serde_json::json!({"can_resume": true, "compactions": 3})
                }
                Message::HubAnswers { .. } => serde_json::json!(true),
                Message::StopSession { .. } => serde_json::json!({"stopped": true}),
                Message::Cancel { .. } => serde_json::Value::Null,
                other => panic!("unexpected lifecycle call {other:?}"),
            };
            responses.receive(Message::Reply { id, ok });
        }
        assert_eq!(launches, 1);
    });
    let target = jobs.target_tool(SESSION, "claude", "claude").unwrap();
    let target = target.unwrap();
    assert_eq!(
        (target.host.as_str(), target.account.as_str()),
        ("remote", "yard-role-surveyor")
    );
    assert_eq!(target.report.signed_in, Some(false));
    jobs.ready(SESSION).unwrap();
    let session = spec(JobKind::Activation, hosts.charter());
    let handle = jobs.start(SESSION, &session).unwrap();
    // The launch mark wins over new configuration, even after rebuilding the router.
    let mut restored = hosts.router();
    restored.workers = jobs.workers.clone();
    restored.send_mid_run = false; // The service host's setting is not the remote session's ack.
    let mut changed = route;
    changed.host = "wrong-host".into();
    restored.route_to(
        SESSION,
        Some(RemoteRole {
            route: changed,
            policy_digest: "b".repeat(64),
        }),
    );
    assert_eq!(restored.start(SESSION, &session).unwrap(), handle);
    assert_eq!(
        restored.send_durable(&handle, 41, "hello").unwrap(),
        harness::Sent::Sent
    );
    assert_eq!(restored.reported_tokens(&handle).unwrap(), Some(12));
    assert_eq!(restored.wait_for(&handle, Duration::ZERO).unwrap(), None);
    assert_eq!(
        restored.compactions_confirmed(&handle, false).unwrap(),
        Some(3)
    );
    assert!(restored.hub_answers(&handle, Duration::ZERO).unwrap());
    assert!(
        restored
            .stop_session(&handle, "session", Duration::ZERO)
            .unwrap()
            .stopped
    );
    restored.stop(SESSION).unwrap();
    fake.join().unwrap();
    connection.close();
    assert!(
        matches!(restored.find(SESSION), Err(PortError::HostDown { host }) if host == "remote")
    );
    assert!(
        matches!(restored.send_durable(&handle, 41, "hello"), Err(PortError::HostDown { host }) if host == "remote")
    );
}

#[test]
fn remote_resume_stays_on_the_original_route() {
    use crate::ports::job_runner::remote::{Connection, Workers};
    use crate::ports::job_runner::role::RemoteRole;
    use crate::worker::protocol::RelayRoute;
    let hosts = Hosts::new("remote-resume");
    let mut jobs = hosts.router();
    let workers = Arc::new(Workers::default());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let remote = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    remote.set_read_timeout(Some(wait::bound())).unwrap();
    let (writer, _) = listener.accept().unwrap();
    let connection = Arc::new(Connection::new("remote", writer));
    workers.insert(connection.clone());
    jobs.workers = Some(workers);
    let route = RelayRoute {
        role: "surveyor".into(),
        activation: 1,
        key: SESSION.into(),
        host: "remote".into(),
        generation: 1,
        uid: own_uid(),
        account: "yard-role-surveyor".into(),
        runner: "configured-role.sock".into(),
        mapping_revision: "mapping-1".into(),
    };
    let saved = |route| RemoteRole {
        route,
        policy_digest: "a".repeat(64),
    };
    jobs.route_to(SESSION, Some(saved(route.clone())));
    let responses = connection.clone();
    let fake = std::thread::spawn(move || {
        let mut reader = BufReader::new(remote);
        for _ in 0..4 {
            let Message::RoleCall { id, route, call } = read(&mut reader).unwrap().unwrap() else {
                panic!("not a role call")
            };
            match *call {
                Message::RoleInventory { .. } => responses.receive(Message::Reply {
                    id,
                    ok: serde_json::Value::Null,
                }),
                Message::RoleLaunch { key, order, .. } => {
                    if key != SESSION {
                        assert_eq!(order.resume.as_deref(), Some(SESSION));
                        assert_eq!(order.prompt.as_deref(), Some("continue"));
                        assert_eq!(route.activation, 2);
                    }
                    responses.receive(Message::Started {
                        id,
                        handle: key.clone(),
                        key,
                        tools: None,
                        nonce: None,
                        head: None,
                    });
                }
                other => panic!("unexpected call {other:?}"),
            }
        }
    });
    let session = spec(JobKind::Activation, hosts.charter());
    let from = jobs.start(SESSION, &session).unwrap();
    // Restarted routing must use the launch mark, even with no configured source.
    jobs.route_to(SESSION, None);
    let next = "t-0-activation-1000-2";
    let refused = |jobs: &RoleRouter, key: &str, from: &JobHandle| {
        let error = jobs.resume(key, from, &session, "continue").unwrap_err();
        assert!(
            error
                .to_string()
                .contains("cannot resume a role session on another route"),
            "{error}"
        );
    };
    refused(&jobs, next, &from); // remote -> local account
    refused(&jobs, OTHER, &from); // remote -> service home
    let mut same = route.clone();
    same.key = next.into();
    same.activation = 2;
    for field in 0..7 {
        let mut changed = same.clone();
        match field {
            0 => changed.host = "other".into(),
            1 => changed.role = "other".into(),
            2 => changed.account = "other".into(),
            3 => changed.runner = "other.sock".into(),
            4 => changed.uid += 1,
            5 => changed.mapping_revision = "mapping-2".into(),
            _ => changed.generation += 1,
        }
        jobs.route_to(next, Some(saved(changed)));
        refused(&jobs, next, &from);
    }
    jobs.route_to(next, Some(saved(same)));
    refused(&jobs, next, &JobHandle(OTHER.into())); // home -> remote
    refused(&jobs, next, &JobHandle("t-0-activation-1000-4".into())); // account -> remote
    assert_eq!(
        jobs.resume(next, &from, &session, "continue").unwrap(),
        JobHandle(next.into())
    );
    fake.join().unwrap();
}

const SESSION: &str = "t-0-activation-1000-1";
const HELPER: &str = "t-0-helper-1000-2";
/// A job of a role with no account.
const OTHER: &str = "t-0-activation-1000-3";

/// `yardd`'s folder beside the role's home, whose runner is not started.
struct Hosts {
    dir: TempDir,
    role: WorkerConfig,
    /// Each harness start appends its working directory, `YARD_URL` and arguments.
    starts: PathBuf,
}

impl Hosts {
    fn new(name: &str) -> Hosts {
        let dir = temp_dir(name);
        for made in ["home", "yardd", "charter"] {
            fs::create_dir_all(dir.join(made)).unwrap();
        }
        let starts = dir.join("starts");
        let config = dir.join("seen-config");
        let program = dir.join("harness.sh");
        // Replays each message, and ends well on one that holds `finish`.
        fs::write(
            &program,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$PWD $YARD_URL $*\" >> {starts:?}\n\
                 printf '%s\\n' \"$YARD_CONFIG\" > {config:?}\nIFS= read -r prompt\n\
                 printf '%s\\n' '{{\"type\":\"system\",\"subtype\":\"init\",\"session_id\":\"s\"}}'\n\
                 while IFS= read -r m; do\n\
                 printf '%s\\n' \"$m\" | sed 's/^{{/{{\"isReplay\":true,/'\n\
                 case \"$m\" in *finish*) printf '%s\\n' '{{\"type\":\"result\",\
                 \"subtype\":\"success\",\"is_error\":false,\"result\":\"The answer.\",\
                 \"session_id\":\"s\"}}'; exit 0;; esac\n\
                 done\n"
            ),
        )
        .unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let role = role_config(&dir.join("home"), own_uid());
        Hosts { dir, role, starts }
    }

    /// `yardd`'s runner of activations, as one start of `yardd` builds it.
    fn router(&self) -> RoleRouter {
        self.router_with(|_| {})
    }

    /// As `router`, with `yardd`'s own runner changed by `change`.
    fn router_with(&self, change: impl FnOnce(&mut LiveConfig)) -> RoleRouter {
        let mut home = worker_config(&self.dir.join("yardd"), "127.0.0.1:1", RIGHT).live();
        let harness = crate::config::Harness {
            program: self.dir.join("harness.sh").display().to_string(),
            models: vec!["model-a".to_string()],
            carries_env: true,
            cache_ttl_minutes: None,
        };
        home.harness = Harnesses {
            table: BTreeMap::from([("claude".to_string(), harness)]),
            idle_secs: 60,
            tool_idle_secs: 60,
            ..Harnesses::default()
        };
        home.briefs = Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs").into();
        change(&mut home);
        let account = RoleAccount {
            account: crate::accounts::user_name(own_uid()).unwrap(),
            socket: self.role.runner.clone(),
        };
        RoleRouter {
            home: LiveJobRunner::new(home),
            send_mid_run: true,
            remote: Box::new(|_| Ok(None)),
            workers: None,
            accounts: BTreeMap::from([("surveyor".to_string(), account)]),
            role_of: Box::new(|key| {
                let role = if key == OTHER { "chief" } else { "surveyor" };
                Ok(Some(role.to_string()))
            }),
        }
    }

    /// `yardd`'s own directory for the job `key`.
    fn at_home(&self, key: &str) -> PathBuf {
        self.dir.join("yardd/worker-jobs").join(key)
    }

    fn at_role(&self, key: &str) -> PathBuf {
        self.role.state.join(key)
    }

    fn charter(&self) -> PathBuf {
        self.dir.join("charter")
    }

    fn started(&self) -> String {
        fs::read_to_string(&self.starts).unwrap_or_default()
    }
}

fn spec(kind: JobKind, worktree: PathBuf) -> JobSpec {
    let session = kind == JobKind::Activation;
    JobSpec {
        models: None,
        command: None,
        quota: Default::default(),
        not_harness: Vec::new(),
        head: None,
        slot: None,
        builds: None,
        ticket: TicketId(0),
        ticket_kind: TicketKind::Task,
        kind,
        edit: false,
        worktree,
        brief: format!(
            "{}\nThe charter.\n{}\nThe ask.",
            crate::brief::FIXED_OPEN,
            crate::brief::FIXED_CLOSE
        ),
        revision: 0,
        findings: Vec::new(),
        authors: Vec::new(),
        family_preference: None,
        builder: None,
        tier: Tier::Normal,
        repair: None,
        check_log: None,
        conflict: None,
        merge_review: None,
        docs: String::new(),
        token: None,
        lane: Default::default(),
        token_limit: None,
        activation: Some(ActivationJob {
            warm_up: false,
            outputs: None,
            id: 1,
            model: "model-a".to_string(),
            timeout_ms: 60_000,
            token: String::new(),
            compact_window_tokens: 0,
            prompt_cache: None,
            auto_mode_settings: session.then(|| "{\"rules\": 1}".to_string()),
            role_tools: None,
            owner_messages: Vec::new(),
            command_output_max_chars: None,
        }),
        build_only: false,
        failed_first: Vec::new(),
        compare_base: false,
    }
}

fn sent(jobs: &RoleRouter, job: &JobHandle, text: &str) {
    let mut last = None;
    wait_until("a message taken", || {
        last = jobs.send(job, text).ok();
        last == Some(harness::Sent::Sent)
    });
}

/// Check the public session reads after the real role runner has launched
/// a job, rather than only reading a prewritten event fixture.
fn assert_logged(hosts: &Hosts, key: &str, ended: bool) {
    use crate::conductor::{ConductorError, Report};
    use crate::service::Lanes;
    use crate::values::github::BaseCi;
    struct NoTickets;
    impl Lanes for NoTickets {
        fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
            unreachable!()
        }
        fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
            unreachable!()
        }
        fn adopt(
            &self,
            _: TicketId,
            _: &str,
            _: &str,
            _: bool,
        ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
            unreachable!()
        }
    }
    let mut config = crate::config::testing::parse(
        &crate::config::testing::team_alerts(&crate::config::testing::full("log.db")),
        &hosts.dir,
    )
    .unwrap();
    config.jobs.state = hosts.at_home(key).parent().unwrap().to_path_buf();
    config.repos.clear();
    let clock = Arc::new(SystemClock);
    let store = Store::open(&config.database, clock.clone()).unwrap();
    if store.session_run(key).unwrap().is_none() {
        if key == SESSION {
            let id = crate::store::testing::ended_activation(
                &store,
                "surveyor",
                (1000, 1001),
                [None; 5],
                "h",
            );
            crate::store::testing::execute(
                &store,
                "UPDATE activations SET key = ?1 WHERE id = ?2",
                rusqlite::params![key, id],
            );
        } else {
            crate::store::testing::execute(
                &store,
                "INSERT INTO jobs(kind, key, started_at, caller) VALUES ('helper', ?1, 1000, 'surveyor')",
                [key],
            );
        }
    }
    let mut dispatcher = crate::dispatcher::Dispatcher::new(
        config,
        clock,
        Arc::new(NoTickets),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    wait_until("the real runner's session log", || {
        dispatcher.tick().unwrap();
        if ended {
            store.session_log_whole(key).unwrap()
        } else {
            store
                .session_run(key)
                .unwrap()
                .is_some_and(|run| run.events > 0)
        }
    });
    dispatcher.settle();
    let runs = store
        .list_session_runs(&crate::store::RunFilter {
            role: Some("surveyor".into()),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(runs.len(), 1);
    let (_, events) = store
        .show_session_run(runs[0].id, 0, None)
        .unwrap()
        .unwrap();
    assert!(events.iter().any(|event| event.text.contains("The ask.")));
    assert_eq!(store.session_log_whole(key).unwrap(), ended);
}

/// Start, message, re-find after both restart, result: all in the role's
/// runner, and nothing of the job in `yardd`'s own.
#[test]
fn a_session_of_a_role_with_an_account_runs_in_its_runner_across_restarts() {
    let hosts = Hosts::new("role-session");
    let hooks = hosts.charter().join(crate::activations::HOOK_SETTINGS);
    fs::create_dir_all(hooks.parent().unwrap()).unwrap();
    fs::write(&hooks, "{\"hooks\": {}}").unwrap();
    let serving = Serving::start(&hosts.role);
    let jobs = hosts.router();
    jobs.ready(SESSION).unwrap();
    let job = jobs
        .start(SESSION, &spec(JobKind::Activation, hosts.charter()))
        .unwrap();
    wait_until("the harness", || !hosts.started().is_empty());

    // It runs in a folder of the role's home, under policy files outside it
    // that only their owner may write.
    let folder = hosts.role.state.with_file_name("session");
    let policy = hosts.charter().join("policy").join(SESSION);
    let started = hosts.started();
    assert!(
        started.starts_with(&fs::canonicalize(&folder).unwrap().display().to_string()),
        "{started}"
    );
    assert!(started.contains(" socket "), "{started}");
    for name in ["settings.json", "system.md"] {
        let path = policy.join(name);
        assert!(started.contains(&path.display().to_string()), "{started}");
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o644, "{name}");
    }
    let settings = fs::read_to_string(policy.join("settings.json")).unwrap();
    for part in ["\"rules\"", "\"hooks\""] {
        assert!(settings.contains(part), "{settings}");
    }
    assert!(hosts.at_role(SESSION).join("order.json").exists());
    assert!(!hosts.at_home(SESSION).join("order.json").exists());
    sent(&jobs, &job, "before");
    assert_logged(&hosts, SESSION, false);

    serving.stop();
    let serving = Serving::start(&hosts.role);
    // `yardd` restarted too, and its config no longer names the account.
    let mut jobs = hosts.router();
    jobs.accounts.clear();
    assert_eq!(jobs.find(SESSION).unwrap().as_ref(), Some(&job));
    assert_eq!(jobs.wait_for(&job, Duration::ZERO).unwrap(), None);
    sent(&jobs, &job, "finish");
    assert_eq!(jobs.wait(&job).unwrap(), JobState::Succeeded);
    let result = jobs.result(&job).unwrap();
    assert!(Path::new(&result.log).starts_with(hosts.at_home(SESSION)));
    assert!(!policy.exists());
    assert!(jobs.can_resume(&job));
    assert_eq!(jobs.send(&job, "late").unwrap(), harness::Sent::Ended);
    assert_logged(&hosts, SESSION, true);
    serving.stop();
}

#[test]
fn a_plain_helper_of_a_role_with_an_account_runs_and_stops_in_its_runner() {
    let hosts = Hosts::new("role-helper");
    let serving = Serving::start(&hosts.role);
    let jobs = hosts.router();
    // It named no folder, so the runner gives it the role's.
    let job = jobs
        .start(HELPER, &spec(JobKind::Helper, PathBuf::new()))
        .unwrap();
    assert!(hosts.at_role(HELPER).join("order.json").exists());
    assert!(!hosts.at_home(HELPER).join("order.json").exists());
    assert_eq!(hosts.router().find(HELPER).unwrap().as_ref(), Some(&job));
    jobs.stop(HELPER).unwrap();
    let state = jobs.wait(&job).unwrap();
    assert_ne!(state, JobState::Succeeded);
    jobs.result(&job).unwrap();
    assert_logged(&hosts, HELPER, true);
    serving.stop();
}

/// A role with no account, and a session from before its role had one, stay
/// in `yardd`'s own runner: the role's runner is not even there.
#[test]
fn other_jobs_stay_in_yardds_own_runner() {
    let hosts = Hosts::new("role-others");
    let mut jobs = hosts.router();
    let accounts = std::mem::take(&mut jobs.accounts);
    for key in [SESSION, OTHER] {
        if key == OTHER {
            jobs.accounts = accounts.clone();
        }
        jobs.ready(key).unwrap();
        jobs.start(key, &spec(JobKind::Activation, hosts.charter()))
            .unwrap();
        assert!(hosts.at_home(key).join("order.json").exists());
    }
    // A later remote route proposal must not relocate an existing local job.
    jobs.route_to(
        OTHER,
        Some(
            serde_json::from_value(serde_json::json!({
                "route": {
                    "role": "chief", "activation": 3, "key": OTHER, "host": "remote",
                    "generation": 1, "uid": own_uid(), "account": "yard-role-chief",
                    "runner": "configured-role.sock", "mapping_revision": "mapping-1"
                },
                "policy_digest": "a".repeat(64)
            }))
            .unwrap(),
        ),
    );
    assert!(!hosts.charter().join("policy").exists());
    for key in [SESSION, OTHER] {
        let job = jobs.find(key).unwrap().unwrap();
        jobs.stop(key).unwrap();
        jobs.wait(&job).unwrap();
    }
}

#[test]
fn an_unreachable_runner_fails_the_start_by_name_and_starts_nothing() {
    let hosts = Hosts::new("role-unreachable");
    let jobs = hosts.router();
    let socket = hosts.role.runner.display().to_string();
    let named = |error: PortError| {
        let error = error.to_string();
        assert!(
            error.contains("cannot be reached") && error.contains(&socket),
            "{error}"
        );
    };
    let handle = |key: &str| JobHandle(key.to_string());
    named(jobs.ready(SESSION).unwrap_err());
    for (key, kind) in [(SESSION, JobKind::Activation), (HELPER, JobKind::Helper)] {
        let spec = spec(kind, hosts.charter());
        named(jobs.start(key, &spec).unwrap_err());
        named(jobs.find(key).unwrap_err());
        named(jobs.stop(key).unwrap_err());
        named(jobs.wait_for(&handle(key), Duration::ZERO).unwrap_err());
        named(jobs.result(&handle(key)).unwrap_err());
        assert!(!hosts.at_home(key).join("order.json").exists());
    }
    named(jobs.send(&handle(SESSION), "hello").unwrap_err());
    assert_eq!(hosts.started(), "");
}

/// The first session on a subject after the switch: the runner never ran
/// the last one, and resumes it by the harness session `yardd` recorded.
#[test]
fn a_session_from_before_the_switch_is_resumed_by_its_saved_id() {
    let hosts = Hosts::new("role-resume");
    let from = "t-0-activation-900-9";
    let before = hosts.at_home(from);
    fs::create_dir_all(&before).unwrap();
    fs::write(before.join("order.json"), "{}").unwrap();
    let serving = Serving::start(&hosts.role);
    let jobs = hosts.router();
    let resume = || {
        jobs.resume(
            SESSION,
            &JobHandle(from.to_string()),
            &spec(JobKind::Activation, hosts.charter()),
            "Go on.",
        )
    };
    // Without a recorded session there is nothing to resume.
    resume().unwrap_err();
    assert_eq!(jobs.find(SESSION).unwrap(), None);
    fs::write(before.join("session"), "saved-id\n").unwrap();
    let job = resume().unwrap();
    wait_until("the harness", || !hosts.started().is_empty());
    let started = hosts.started();
    assert!(started.contains("--resume saved-id"), "{started}");
    assert!(hosts.at_role(SESSION).join("order.json").exists());
    jobs.stop(SESSION).unwrap();
    jobs.wait(&job).unwrap();
    serving.stop();
}

/// A harness whose sessions get no environment builds its job commands from
/// the job's: they name the config that holds the role socket's path.
#[test]
fn a_job_in_a_roles_runner_is_told_the_config_that_names_its_socket() {
    let hosts = Hosts::new("role-config");
    let serving = Serving::start(&hosts.role);
    let config = hosts.dir.join("yard.toml");
    let jobs = hosts.router_with(|home| home.credential_config = Some(config.clone()));
    let job = jobs
        .start(HELPER, &spec(JobKind::Helper, PathBuf::new()))
        .unwrap();
    let seen = hosts.dir.join("seen-config");
    wait_until("the harness", || {
        fs::read_to_string(&seen).is_ok_and(|text| text.ends_with('\n'))
    });
    assert_eq!(
        fs::read_to_string(&seen).unwrap().trim_end(),
        config.display().to_string()
    );
    jobs.stop(HELPER).unwrap();
    jobs.wait(&job).unwrap();
    serving.stop();
}

/// An edit job's worktree is `yardd`'s, so it runs there though its caller
/// has an account (harness.md, Edit mode).
#[test]
fn an_edit_job_of_a_caller_with_an_account_runs_in_yardds_own_runner() {
    let hosts = Hosts::new("role-edit");
    let serving = Serving::start(&hosts.role);
    let mut jobs = hosts.router();
    let store = crate::store::testing::store().0;
    let edit = store.new_caller_helper("surveyor", "model-a").unwrap();
    let worktree = hosts.dir.join("yardd/edit-worktree");
    fs::create_dir_all(&worktree).unwrap();
    store
        .set_job_edit(
            edit.id,
            &crate::store::EditJob {
                preparing: false,
                repo: "example/widgets".to_string(),
                base: "main".to_string(),
                gate: None,
                worktree: worktree.display().to_string(),
            },
        )
        .unwrap();
    let store = std::sync::Mutex::new(store);
    jobs.role_of = Box::new(move |key| Ok(store.lock().unwrap().role_of_job(key).unwrap()));
    let mut order = spec(JobKind::Helper, worktree.clone());
    order.edit = true;
    let job = jobs.start(&edit.key, &order).unwrap();
    assert!(hosts.at_home(&edit.key).join("order.json").exists());
    assert!(!hosts.at_role(&edit.key).join("order.json").exists());
    jobs.stop(&edit.key).unwrap();
    jobs.wait(&job).unwrap();
    serving.stop();
}

/// A harness whose sessions get no environment has no conversation the other
/// account could hold: the resume fails at launch, leaving the key free for
/// the fresh start that follows (roles.md section 7).
#[test]
fn a_refused_resume_across_accounts_leaves_the_key_for_a_fresh_start() {
    let hosts = Hosts::new("role-resume-bare");
    let from = "t-0-activation-900-9";
    let before = hosts.at_home(from);
    fs::create_dir_all(&before).unwrap();
    fs::write(before.join("order.json"), "{}").unwrap();
    fs::write(before.join("session"), "saved-id\n").unwrap();
    let serving = Serving::start(&hosts.role);
    let jobs =
        hosts.router_with(|home| home.harness.table.get_mut("claude").unwrap().carries_env = false);
    let session = spec(JobKind::Activation, hosts.charter());
    jobs.resume(SESSION, &JobHandle(from.to_string()), &session, "Go on.")
        .unwrap_err();
    assert_eq!(jobs.find(SESSION).unwrap(), None);
    let job = jobs.start(SESSION, &session).unwrap();
    let order = fs::read_to_string(hosts.at_role(SESSION).join("order.json")).unwrap();
    assert!(order.contains("\"resume\":null"), "{order}");
    jobs.stop(SESSION).unwrap();
    jobs.wait(&job).unwrap();
    serving.stop();
}
