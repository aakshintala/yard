use super::*;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::JobKind;
use crate::store::testing::store;
use crate::store::{Caps, DeployStep, NewToken, PostFilter};
use crate::testing::TempDir;

/// The build of the yardd under test, and the full commit of it.
const BUILD: &str = "0123456789ab";
const OWN: &str = "0123456789abcdef0123456789abcdef01234567";
const OTHER: &str = "fedcba9876543210fedcba9876543210fedcba98";
const BEFORE: Caps = Caps {
    lanes: 4,
    builds: 2,
};

/// An unconfirmed deploy whose drain set every cap to 0, on hosts `mac`,
/// with caps of its own before, and `box`, with none.
struct Rig {
    store: Store,
    _dir: TempDir,
    path: PathBuf,
    workers: Workers,
    watch: Watch,
    deploy: Deploy,
    install: String,
    now: Duration,
}

fn rig(name: &str) -> Rig {
    let (store, _): (Store, std::sync::Arc<FakeClock>) = store();
    let dir = TempDir::new("deploy", name);
    let path = dir.join("result.json");
    store.set_caps("mac", BEFORE).unwrap();
    store.set_job_cap("mac", 9).unwrap();
    let hosts = ["mac".to_string(), "box".to_string()];
    let deploy = store.begin_deploy(OTHER, &hosts).unwrap().unwrap();
    let zero = Caps {
        lanes: 4,
        builds: 0,
    };
    for host in &hosts {
        store.set_caps(host, zero).unwrap();
        store.set_job_cap(host, 0).unwrap();
    }
    store.deploy_request(deploy.id).unwrap();
    store.deploy_step(deploy.id, DeployStep::Yardd).unwrap();
    let install = store.deploy_request(deploy.id).unwrap().unwrap();
    assert_eq!(install, format!("{}-2", deploy.name()));
    Rig {
        watch: Watch::new(path.clone()).of_build(BUILD),
        workers: Workers::default(),
        now: Duration::from_secs(1000),
        store,
        _dir: dir,
        path,
        deploy,
        install,
    }
}

/// The drain waits for a started build and not for a started check, which
/// runs on through the restart (worker.md section 9a, t-2330).
#[test]
fn a_drain_does_not_wait_for_a_running_check() {
    let rig = rig("drain-checks");
    let text = crate::config::testing::full("yard.db");
    let config = crate::config::Config::parse(&text, &rig._dir).unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    let id = crate::store::testing::ticket(&rig.store, "work", &[]).id;
    let run = rig.store.start_run(id, &host).unwrap();
    let mut keys = Vec::new();
    for kind in [JobKind::Build, JobKind::Check] {
        let job = rig.store.new_job(run, id, kind).unwrap();
        rig.store.set_job_handle(job.id, &job.key).unwrap();
        keys.push(job.key);
    }
    let shared = crate::service::Shared::new(1);
    let waits = super::run::running_jobs(&rig.store, &config, &shared, &rig.deploy).unwrap();
    let waits: Vec<_> = waits.into_iter().map(|(_, job)| job.key).collect();
    assert_eq!(waits, keys[..1]);
}

#[test]
fn fallback_install_remains_back_after_worker_reregisters() {
    use crate::ports::job_runner::remote::Connection;
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    let rig = rig("fallback-reregister");
    let text = crate::config::testing::full("yard.db");
    let mut config = crate::config::Config::parse(&text, &rig._dir).unwrap();
    let host = config.hosts.keys().next().unwrap().clone();
    config.hosts.get_mut(&host).unwrap().worker_token = Some(PathBuf::from("token"));
    config.service.host = "own-host".to_string();
    let mut deploy = rig.store.deploy().unwrap().unwrap();
    deploy
        .caps
        .insert(host.clone(), *deploy.caps.values().next().unwrap());
    let shared = crate::service::Shared::new(1);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let _peer = listener.accept().unwrap();
    assert!(
        shared
            .workers
            .insert(Arc::new(Connection::new(&host, stream)))
    );
    let request = deploy.request_id();
    let answer: crate::update_helper::Answer =
        serde_json::from_str(&line(&request, "install", "installed", OWN)).unwrap();
    shared.helpers.registered_install(&host, answer);
    assert!(super::run::not_back(&config, &shared, &deploy).is_empty());
    let fallback: crate::update_helper::Answer = serde_json::from_str(&line(
        &format!("{request}-install"),
        "install",
        "installed",
        OWN,
    ))
    .unwrap();
    shared.helpers.registered_install(&host, fallback);
    assert!(
        super::run::not_back(&config, &shared, &deploy).is_empty(),
        "a reconnected worker with a successful fallback must still count as back"
    );
}

/// A result of `action` for request `id`, in the updater's own form.
fn line(id: &str, action: &str, outcome: &str, running: &str) -> String {
    serde_json::json!({
        "id": id, "action": action, "commit": OTHER, "outcome": outcome,
        "reason": "the updater's words", "running": running,
        "from": 1_000_000_000, "to": 1_000_000_300,
    })
    .to_string()
}

impl Rig {
    fn write(&self, text: &str) {
        std::fs::write(&self.path, text).unwrap();
    }

    /// Check once, `seconds` later: whether the deploy still holds yardd.
    fn held(&mut self, seconds: u64) -> bool {
        self.now += Duration::from_secs(seconds);
        self.watch
            .check(&self.store, &self.workers, Some("chief"), self.now)
            .unwrap()
            .is_some()
    }

    /// yardd starts again: only the store and the file are kept.
    fn restart(&mut self) {
        self.watch = Watch::new(self.path.clone()).of_build(BUILD);
    }

    /// Each post the chief got: what shows, then its detail.
    fn told(&self) -> Vec<String> {
        let filter = PostFilter {
            addressee: "chief",
            after: 0,
            kind: None,
            open_questions: false,
        };
        let posts = self.store.read_posts(&filter).unwrap();
        posts
            .into_iter()
            .map(|post| format!("{}\n{}", post.body, post.detail.unwrap_or_default()))
            .collect()
    }

    /// The deploy has ended, asks for nothing more, and the caps are back.
    fn assert_ended(&self) {
        assert_eq!(self.store.deploy().unwrap(), None);
        assert_eq!(self.store.deploy_request(self.deploy.id).unwrap(), None);
        assert_eq!(self.store.caps("mac").unwrap(), Some(BEFORE));
        assert_eq!(self.store.job_cap("mac").unwrap(), Some(9));
        assert_eq!(self.store.caps("box").unwrap(), None);
        assert_eq!(self.store.job_cap("box").unwrap(), None);
    }

    /// The deploy goes on, with the request and the drained caps it had.
    fn assert_running(&self) {
        let deploy = self.store.deploy().unwrap().unwrap();
        assert_eq!(deploy.id, self.deploy.id);
        assert_eq!(deploy.confirmed_at, None);
        assert_eq!(self.store.job_cap("mac").unwrap(), Some(0));
    }
}

#[test]
fn only_an_installed_answer_to_the_deploys_own_request_confirms_it() {
    let mut rig = rig("installed");
    let (own, name) = (rig.install.clone(), rig.deploy.name());
    for text in [
        line(&own, "install", "working", OWN),
        line(&own, "install", "answering", OWN),
        line(&format!("{name}-1"), "install", "installed", OWN),
        line(&format!("{name}0-2"), "install", "installed", OWN),
        line("deploy-999-2", "install", "installed", OWN),
        line("deploy-999-2", "install", "restored", OWN),
        line(&own, "install", "installed", OWN).replace(&format!("\"{own}\""), "null"),
    ] {
        rig.write(&text);
        assert!(rig.held(1), "{text}");
        rig.assert_running();
    }
    rig.write(&line(&format!("{name}-3"), "keep", "installed", OWN));
    assert!(!rig.held(1));
    let deploy = rig.store.deploy().unwrap().unwrap();
    assert!(deploy.confirmed_at.is_some());
    assert_eq!(rig.told(), Vec::<String>::new());
}

#[test]
fn a_restored_store_ends_the_deploy_with_the_caps_back_and_one_post() {
    let mut rig = rig("restored");
    // The old yardd starts on `working` and finds `restored` a moment later.
    rig.write(&line(&rig.install, "install", "working", OWN));
    assert!(rig.held(0));
    rig.write(&line(&rig.install, "install", "restored", OWN));
    assert!(!rig.held(1));
    rig.assert_ended();
    let told = rig.told();
    assert_eq!(told.len(), 1, "{told:?}");
    for part in [
        "rolled back",
        "from 2001-09-09T01:46:40Z to 2001-09-09T01:51:40Z. Senders must check.",
        "the updater's words",
    ] {
        assert!(told[0].contains(part), "{part}: {}", told[0]);
    }

    // The file goes on saying it, over a restart too.
    rig.restart();
    assert!(!rig.held(2000));
    assert_eq!(rig.told().len(), 1);
}

#[test]
fn a_new_yardd_that_never_started_lost_nothing() {
    let mut rig = rig("never-started");
    let text = line(&rig.install, "install", "restored", OWN);
    rig.write(&text.replace("1000000000", "null"));
    assert!(!rig.held(0));
    rig.assert_ended();
    let told = rig.told();
    assert!(told[0].contains("no post or command was lost"), "{told:?}");
}

#[test]
fn a_file_that_says_nothing_holds_the_deploy_and_the_chief_is_told_once() {
    type Make = fn(&Rig);
    let cases: [(&str, Make); 3] = [
        ("missing", |_| {}),
        // A folder cannot be read as a file, whoever the tests run as.
        ("unreadable", |rig| std::fs::create_dir(&rig.path).unwrap()),
        ("half-written", |rig| {
            rig.write(&line(&rig.install, "install", "installed", OWN)[..60]);
        }),
    ];
    for (name, make) in cases {
        let mut rig = rig(name);
        make(&rig);
        assert!(rig.held(0), "{name}");
        assert!(rig.held(20 * 60 - 1), "{name}");
        assert_eq!(rig.told(), Vec::<String>::new(), "{name}");
        assert!(rig.held(1), "{name}");
        let told = rig.told();
        assert_eq!(told.len(), 1, "{name}: {told:?}");
        assert!(told[0].contains("cannot be read"), "{name}: {}", told[0]);
        assert!(told[0].contains("yard deploy stop"), "{name}: {}", told[0]);

        rig.restart();
        assert!(rig.held(1) && rig.held(3000), "{name}");
        assert_eq!(rig.told().len(), 1, "{name}: once a deploy");
        rig.assert_running();
        let request = rig.store.deploy().unwrap().unwrap().request_id();
        assert_eq!(request, rig.install, "{name}: nothing more is asked for");
    }
}

#[test]
fn a_result_without_one_of_its_fields_ends_nothing() {
    for outcome in ["installed", "restored", "refused"] {
        for field in [
            "id", "action", "commit", "outcome", "reason", "running", "from", "to",
        ] {
            let case = format!("{outcome} without {field}");
            let mut rig = rig("incomplete");
            let whole = line(&rig.install, "install", outcome, OWN);
            let mut value: serde_json::Value = serde_json::from_str(&whole).unwrap();
            value.as_object_mut().unwrap().remove(field).unwrap();
            rig.write(&value.to_string());
            assert!(rig.held(0) && rig.held(20 * 60 - 1), "{case}");
            assert_eq!(rig.told(), Vec::<String>::new(), "{case}");
            assert!(rig.held(1), "{case}");
            rig.assert_running();
            let told = rig.told();
            assert_eq!(told.len(), 1, "{case}: {told:?}");
            assert!(told[0].contains("cannot be read"), "{case}: {}", told[0]);

            rig.write(&whole);
            assert!(!rig.held(1), "{case}: the whole result is acted on");
        }
    }
}

#[test]
fn a_null_field_is_a_whole_result() {
    let mut rig = rig("nulls");
    let text = serde_json::json!({
        "id": rig.install, "action": null, "commit": null, "outcome": "restored",
        "reason": null, "running": null, "from": null, "to": null,
    });
    rig.write(&text.to_string());
    assert!(!rig.held(0));
    rig.assert_ended();
}

#[test]
fn a_deploy_that_ends_without_its_build_finishes_the_held_rotations() {
    for outcome in ["restored", "refused"] {
        let mut rig = rig("rotation");
        let token = |hash: &str| NewToken {
            identity: "worker:mac".to_string(),
            hash: hash.to_string(),
            scope: serde_json::json!({}),
            bind_uid: None,
            ticket: None,
            claim_gen: None,
            expires_at: None,
        };
        let old = rig.store.issue_token(&token("h1"), "admin").unwrap();
        let replacement = rig
            .store
            .rotate_token(old.id, &token("h2"), "worker:mac")
            .unwrap()
            .unwrap();
        let live = |rig: &Rig| -> Vec<i64> {
            let tokens = rig.store.live_tokens().unwrap();
            tokens.iter().map(|token| token.id).collect()
        };
        // First used while the deploy is unconfirmed.
        assert!(rig.store.token_used(replacement.id, "socket:1").unwrap());
        rig.write(&line(&rig.install, "install", "working", OWN));
        assert!(rig.held(0), "{outcome}");
        assert_eq!(live(&rig), [old.id, replacement.id], "{outcome}");

        rig.write(&line(&rig.install, "install", outcome, OWN));
        assert!(!rig.held(1), "{outcome}");
        rig.assert_ended();
        assert_eq!(live(&rig), [replacement.id], "{outcome}");
    }
}

#[test]
fn a_refused_install_with_this_build_running_fails_the_deploy() {
    for action in ["install", "previous"] {
        let mut rig = rig("refused");
        rig.write(&line(&rig.install, action, "refused", OWN));
        assert!(!rig.held(0), "{action}");
        rig.assert_ended();
        let told = rig.told();
        assert_eq!(told.len(), 1, "{told:?}");
        assert!(told[0].contains("failed"), "{}", told[0]);
        assert!(told[0].contains("the updater's words"), "{}", told[0]);
    }
}

#[test]
fn a_refused_install_with_another_build_running_holds_and_tells_once() {
    let mut rig = rig("refused-other");
    let own = rig.install.clone();
    rig.write(&line(&own, "install", "refused", OTHER));
    assert!(rig.held(0) && rig.held(1) && rig.held(3000));
    rig.assert_running();
    let told = rig.told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains(OTHER), "{}", told[0]);

    // It still reads the file.
    rig.write(&line(&own, "install", "restored", OWN));
    assert!(!rig.held(1));
    rig.assert_ended();
}

#[test]
fn a_refusal_of_another_request_tells_once_it_has_stayed_a_minute() {
    let mut rig = rig("refused-id");
    rig.write(&line("deploy-999-2", "install", "refused", OWN));
    assert!(rig.held(0) && rig.held(59));
    // The updater takes this deploy's request: the refusal was an old one.
    rig.write(&line(&rig.install, "install", "working", OWN));
    assert!(rig.held(1));
    rig.write(&line("deploy-999-2", "install", "refused", OWN));
    assert!(rig.held(1) && rig.held(59));
    assert_eq!(rig.told(), Vec::<String>::new());
    assert!(rig.held(1) && rig.held(1));
    assert_eq!(rig.told().len(), 1);
    rig.assert_running();
}

#[test]
fn a_refused_keep_or_undo_waits_for_the_updaters_own_undo() {
    for action in ["keep", "undo"] {
        let mut rig = rig("refused-keep");
        let id = rig.store.deploy_request(rig.deploy.id).unwrap().unwrap();
        rig.write(&line(&id, action, "refused", OWN));
        assert!(rig.held(0) && rig.held(20 * 60 - 1), "{action}");
        assert_eq!(rig.told(), Vec::<String>::new(), "{action}");
        rig.assert_running();
        assert!(rig.held(1), "{action}");
        assert_eq!(rig.told().len(), 1, "{action}: no end in 20 minutes");

        // The updater's own undo answers the install.
        rig.write(&line(&rig.install, "install", "restored", OWN));
        assert!(!rig.held(1), "{action}");
        rig.assert_ended();
    }
}

#[test]
fn drain_keeps_a_cross_host_job_when_its_lane_is_excluded() {
    let (store, _) = store();
    let dir = TempDir::new("deploy", "cross-host-drain");
    let config = crate::config::Config::parse(
        &(crate::config::testing::full("yard.db").replace("lane-host", "box")
            + "\n[hosts.mac]\nlanes = 1\nbuilds = 1\n"),
        dir.path(),
    )
    .unwrap();
    assert!(config.hosts.contains_key("mac"));
    assert!(config.hosts.contains_key("box"));
    let ticket = store
        .new_ticket(&crate::store::testing::new_ticket("job", &[]))
        .unwrap();
    let lane = store.start_run(ticket.id, "box").unwrap();
    let job = store
        .new_job(lane, ticket.id, crate::ports::job_runner::JobKind::Build)
        .unwrap();
    store.set_job_host(job.id, "mac").unwrap();
    store.set_job_handle(job.id, &job.key).unwrap();
    let hosts = vec!["mac".to_string(), "box".to_string()];
    let mut deploy = store.begin_deploy(OTHER, &hosts).unwrap().unwrap();
    let shared = crate::service::Shared::new(1);
    let before = super::run::running_jobs(&store, &config, &shared, &deploy).unwrap();
    assert_eq!(before.len(), 1);
    deploy.without.push("box".to_string());
    let after = super::run::running_jobs(&store, &config, &shared, &deploy).unwrap();
    assert_eq!(
        after.len(),
        1,
        "excluding the disconnected lane must not discard the live job on mac"
    );
    assert_eq!(after[0].0, "mac");
}

#[test]
fn with_no_chief_the_owner_is_told() {
    let mut rig = rig("owner");
    rig.write(&line(&rig.install, "install", "refused", OWN));
    let held = rig.watch.check(&rig.store, &rig.workers, None, rig.now);
    assert_eq!(held.unwrap(), None);
    let filter = PostFilter {
        addressee: OWNER,
        after: 0,
        kind: Some(PostKind::Alert),
        open_questions: false,
    };
    assert_eq!(rig.store.read_posts(&filter).unwrap().len(), 1);
}
