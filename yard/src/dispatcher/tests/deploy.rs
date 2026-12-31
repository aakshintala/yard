//! A yardd started by a deploy does nothing until the updater's result says
//! its build is kept, or that the deploy ended without it (worker.md,
//! section 9a).

use super::*;
use crate::StoreConfig;
use crate::config::CiVerdict;
use crate::ports::clock::fake::FakeClock;
use crate::ports::job_runner::{JobRunner, fake::FakeJobRunner};
use crate::store::{ActivationState, DeployStep, NewPost, PostKind};

/// Notes each thing it is asked to do that starts work or writes to GitHub.
#[derive(Default)]
struct Noted(Mutex<BTreeSet<&'static str>>);

impl Noted {
    fn note(&self, what: &'static str) {
        self.0.lock().unwrap().insert(what);
    }

    fn all(&self) -> Vec<&'static str> {
        self.0.lock().unwrap().iter().copied().collect()
    }
}

impl Lanes for Noted {
    fn pass(&self, ticket: TicketId, shared: &Shared) -> Result<Report, ConductorError> {
        self.note("pass");
        Failing.pass(ticket, shared)
    }

    fn main_ci(&self, _: &str) -> Result<BaseCi, ConductorError> {
        Ok(BaseCi::Green)
    }

    fn adopt(
        &self,
        _: TicketId,
        _: &str,
        _: &str,
        _: bool,
    ) -> Result<Vec<EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }

    fn sync_issues(&self, _: &str, _: bool, _: &Shared) -> Result<(), ConductorError> {
        self.note("issues");
        Ok(())
    }

    fn hand_verdicts(
        &self,
        _: &Store,
        _: &crate::conductor::settings::Settings<'_>,
        _: &str,
    ) -> Result<Vec<crate::conductor::HandVerdict>, ConductorError> {
        self.note("verdicts");
        Ok(Vec::new())
    }

    fn activation_jobs(&self) -> Result<Box<dyn JobRunner>, PortError> {
        self.note("activations");
        Ok(Box::new(FakeJobRunner::new()))
    }
}

#[test]
fn a_yardd_in_a_deploy_starts_nothing_until_the_result_says_installed() {
    let (mut config, dir) = config("deploy");
    let charter = dir.join("charter.md");
    let text = format!("# Role\n{}", crate::config::testing::MAY_DECIDE);
    std::fs::write(&charter, text).unwrap();
    config.authority.path = Some(crate::config::testing::authority_file(&dir));
    config.authority.auto_mode_rules = Some(crate::config::testing::rules_file(&dir));
    config.jobs.briefs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("briefs");
    let role: crate::config::Role = toml::from_str(&format!(
        "charter = {charter:?}\nmodel = {{ model = \"model-a\", family = \"family-a\" }}\nmax_tokens_per_day = 1000000\nimprove_every_hours = 0\n"
    ))
    .unwrap();
    config.roles = Some([("flywheel".to_string(), role)].into());
    for repo in config.repos.values_mut() {
        repo.ci_verdict = Some(CiVerdict::Strict);
    }
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    let ready = ticket(&store, "ready", &[]).id;
    let post = NewPost {
        sender: "surveyor".into(),
        addressee: Some("flywheel".into()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Look at this.".into(),
    };
    store.new_post(&post).unwrap();
    let states = || -> Vec<ActivationState> {
        let rows = store.activations(None, None).unwrap();
        rows.iter().map(|row| row.state).collect()
    };
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store.deploy_step(deploy.id, DeployStep::Yardd).unwrap();
    let install = store.deploy_request(deploy.id).unwrap().unwrap();

    let lanes = Arc::new(Noted::default());
    let shared = Arc::new(Shared::new(1));
    let mut dispatcher =
        Dispatcher::new(config.clone(), clock.clone(), lanes.clone(), shared.clone()).unwrap();
    dispatcher.update = crate::service::deploy::Watch::new(dir.join("result.json"));
    let result = |id: &str, outcome: &str| {
        let text = format!(
            r#"{{"id":"{id}","action":"keep","commit":null,"outcome":"{outcome}","reason":"","running":"abc123","from":1,"to":2}}"#
        );
        std::fs::write(dir.join("result.json"), text).unwrap();
    };
    let mut quiet = |when: &str| {
        clock.advance(Duration::from_secs(120));
        assert_eq!(dispatcher.tick().unwrap(), Vec::new(), "{when}");
        dispatcher.settle();
        assert!(lanes.all().is_empty(), "{when}: {:?}", lanes.all());
        assert_eq!(states(), [ActivationState::Queued], "{when}");
    };

    quiet("with no result file");
    result(&install, "answering");
    quiet("while the updater waits for the keep");
    store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
    quiet("while the other hosts install");
    let keep = store.deploy_request(deploy.id).unwrap().unwrap();
    result(&install, "installed");
    quiet("on an answer to an earlier request");
    // `yard run` goes through the same admission.
    let refused = admit(
        &store,
        &config,
        &*lanes,
        &shared,
        ready,
        None,
        &mut Medians::default(),
    )
    .unwrap()
    .unwrap_err();
    assert!(refused.contains(&deploy.name()), "{refused}");

    result(&keep, "installed");
    clock.advance(Duration::from_secs(120));
    assert_eq!(dispatcher.tick().unwrap(), vec![ready]);
    dispatcher.settle();
    assert_eq!(
        lanes.all(),
        ["activations", "issues", "pass", "verdicts"],
        "everything goes on"
    );
    assert_eq!(states(), [ActivationState::Running]);
}

#[test]
fn a_deploy_that_ended_without_its_build_lets_the_same_tick_work() {
    for outcome in ["restored", "refused"] {
        let (config, dir) = config(&format!("deploy-{outcome}"));
        let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
        let store = Store::open_configured(&config, clock.clone()).unwrap();
        let ready = ticket(&store, "ready", &[]).id;
        let host = config.hosts.keys().next().unwrap().clone();
        let hosts = std::slice::from_ref(&host);
        let deploy = store.begin_deploy("abc123", hosts).unwrap().unwrap();
        store.set_job_cap(&host, 0).unwrap();
        store.deploy_step(deploy.id, DeployStep::Yardd).unwrap();
        let install = store.deploy_request(deploy.id).unwrap().unwrap();

        let lanes = Arc::new(Noted::default());
        let shared = Arc::new(Shared::new(1));
        let mut dispatcher = Dispatcher::new(config, clock.clone(), lanes.clone(), shared).unwrap();
        dispatcher.update =
            crate::service::deploy::Watch::new(dir.join("result.json")).of_build("0123456789ab");
        assert_eq!(dispatcher.tick().unwrap(), Vec::new(), "{outcome}");

        let text = format!(
            r#"{{"id":"{install}","action":"install","commit":"abc123","outcome":"{outcome}","reason":"no","running":"0123456789abcdef","from":1,"to":2}}"#
        );
        std::fs::write(dir.join("result.json"), text).unwrap();
        clock.advance(Duration::from_secs(120));
        assert_eq!(dispatcher.tick().unwrap(), vec![ready], "{outcome}");
        dispatcher.settle();
        assert!(lanes.all().contains(&"pass"), "{outcome}");
        assert_eq!(store.deploy().unwrap(), None, "{outcome}");
        assert_eq!(store.job_cap(&host).unwrap(), None, "{outcome}");
    }
}
