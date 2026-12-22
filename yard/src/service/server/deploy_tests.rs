//! What a yardd whose deploy is not confirmed answers and what it refuses
//! (worker.md, section 9a).

use super::*;
use crate::conductor::ConductorError;
use crate::config::Config;
use crate::ports::clock::fake::FakeClock;
use crate::store::{Deploy, DeployStep};
use crate::types::Timestamp;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Counts the times it is asked to write a repo's issues to GitHub.
#[derive(Default)]
struct Issues(AtomicUsize);

impl Lanes for Issues {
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
    fn sync_issues(&self, _: &str, _: bool) -> Result<(), ConductorError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

struct World {
    server: Server,
    lanes: Arc<Issues>,
    store: Store,
    deploy: Deploy,
    _dir: crate::testing::TempDir,
}

/// A server on a store whose deploy is at the workers step, unconfirmed.
fn world(name: &str) -> World {
    let dir = crate::testing::TempDir::new("deploy", name);
    let config = Config::parse(&crate::config::testing::text("yard.db"), dir.path()).unwrap();
    let clock = Arc::new(FakeClock::new(Timestamp(1_800_000_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
    let lanes = Arc::new(Issues::default());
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
    /// Send `args` as admin.
    fn send(&self, args: &[&str]) -> Result<Output, String> {
        self.send_as(actor::Actor::Admin, args)
    }

    fn send_as(&self, actor: actor::Actor, args: &[&str]) -> Result<Output, String> {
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
    let refused: [&[&str]; 9] = [
        &issue,
        &["token", "rotate"],
        &["token", "revoke", "--all"],
        &["gh-token", "--repo", "example/widgets"],
        &["run", "t-1"],
        &["adopt", "t-1", "--note", "by hand"],
        &["job", "retool", "1", "--why", "a fix"],
        &["role", "remove", "surveyor"],
        &["lane", "stop", "t-1", "--why", "enough"],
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
    }
    assert_eq!(world.store.audit_rows().unwrap(), audited);
    assert!(world.store.live_tokens().unwrap().is_empty());

    world.store.confirm_deploy(world.deploy.id).unwrap();
    world.send(&issue).unwrap();
    assert_eq!(world.store.live_tokens().unwrap().len(), 1);
}

#[test]
fn reads_and_posts_work_and_a_new_ticket_gets_its_issue_later() {
    let world = world("answers");
    world.send(&["token", "list"]).unwrap();
    world.send(&["ticket", "list"]).unwrap();
    let post = [
        "post", "--from", "surveyor", "--to", "flywheel", "--kind", "post", "--text", "hello",
    ];
    world.send(&post).unwrap();
    let new = [
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "one",
        "--summary",
        "Adds one.",
        "--body-file",
        "-",
    ];
    let filed = world.send(&new).unwrap();
    assert!(
        filed.notes.iter().any(|note| note.contains("not finished")),
        "{:?}",
        filed.notes
    );
    assert_eq!(world.store.list_tickets().unwrap().len(), 1);
    assert_eq!(world.lanes.0.load(Ordering::SeqCst), 0);

    world.store.confirm_deploy(world.deploy.id).unwrap();
    world.send(&new).unwrap();
    assert_eq!(world.lanes.0.load(Ordering::SeqCst), 1);
}
