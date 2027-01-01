//! t-2903: a `host:<name>` label marks its ticket (identities.md, section 3):
//! one the poll carried from its issue, and never over what a role did since
//! the dispatcher listed it.

use super::host_fit::RefusesSteps;
use super::*;
use crate::ports::github::Issue;
use crate::ports::github::fake::FakeCodeHost;
use crate::ports::job_runner::remote::Connection;
use crate::types::IssueNumber;
use crate::worker::protocol::Message;
use serde_json::json;
use std::net::{TcpListener, TcpStream};

const REPO: &str = "example/widgets";

/// The test config, importing `yard` issues, with a second host `far-host`
/// whose jobs run on a worker.
pub(super) fn far_config(name: &str) -> (Config, TempDir) {
    let dir = TempDir::new("disp", name);
    let text = crate::config::testing::full("yard.db").replacen(
        "[repos.\"example/widgets\"]\n",
        "[repos.\"example/widgets\"]\nlabels = [\"bug\", \"host:*\"]\nonly_label = \"yard\"\n\
         team_logins = [\"member\"]\n",
        1,
    ) + "\n[repos.\"example/widgets\".import]\nkind = { \"bug\" = \"bug\" }\ntriage = \"surveyor\"\n";
    let mut config =
        crate::config::testing::parse(&crate::config::testing::team_alerts(&text), dir.path())
            .unwrap();
    for repo in config.repos.values_mut() {
        repo.required_checks.clear();
        repo.main_checks.clear();
    }
    let mut far = config.hosts.values().next().unwrap().clone();
    far.worker_token = Some("token".into());
    config.hosts.insert("far-host".to_string(), far);
    (config, dir)
}

/// Connect `far-host`'s worker, which takes only marked tickets. The far end
/// of its connection is returned to hold it open.
pub(super) fn connect_far(shared: &Shared) -> TcpStream {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let peer = listener.accept().unwrap().0;
    let connection = Arc::new(Connection::new("far-host", stream));
    connection.receive(Message::Capacity {
        lanes: Some(1),
        builds: Some(1),
        jobs: None,
        repos: vec![REPO.to_string()],
        only_marked: true,
        refuse_harness: Vec::new(),
        check_env: Vec::new(),
        test_threads: None,
        os: None,
        split: false,
    });
    assert!(shared.workers.insert(connection));
    shared
        .slots("far-host")
        .set_gauges(Some(Default::default()));
    peer
}

fn fake_clock() -> Arc<dyn Clock> {
    Arc::new(crate::ports::clock::fake::FakeClock::new(Timestamp(1_000)))
}

/// Poll one issue by `author` labelled `host:far-host`, then end the park
/// that holds it for triage, and return its ticket.
fn import(store: &Store, config: &Config, author: &str) -> TicketId {
    let github = FakeCodeHost::new();
    github.add_issue(Issue {
        number: IssueNumber(1),
        title: "Issue 1".to_string(),
        body: "The body.".to_string(),
        labels: vec!["yard".to_string(), "host:far-host".to_string()],
        milestone: None,
        author: author.to_string(),
    });
    let keep = |text: &str| Ok(text.to_string());
    let polled = crate::sync::poll(store, config, &github, REPO, &keep, &|| true).unwrap();
    let id = polled.made[0];
    store
        .append_event(id, crate::dispatcher::UNPARKED, &json!({}))
        .unwrap();
    id
}

#[test]
fn access_only_host_label_leaves_ticket_unmarked() {
    let (mut config, _dir) = far_config("label-access-only");
    let clock = fake_clock();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = import(&store, &config, "member");
    config.repos.get_mut(REPO).unwrap().access_only = true;
    let lanes = Arc::new(RefusesSteps {
        refusing: Vec::new(),
        ran_on: Mutex::new(Vec::new()),
    });
    let mut dispatcher = Dispatcher::new(config, clock, lanes, Arc::new(Shared::new(4))).unwrap();
    dispatcher.tick().unwrap();
    assert_eq!(store.ticket(id).unwrap().host_mark, None);
}

#[test]
fn a_host_label_the_poll_carried_marks_and_places_the_ticket() {
    let (config, _dir) = far_config("label-import");
    let clock = fake_clock();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = import(&store, &config, "member");
    let shared = Arc::new(Shared::new(4));
    let _peer = connect_far(&shared);
    let lanes = Arc::new(RefusesSteps {
        refusing: Vec::new(),
        ran_on: Mutex::new(Vec::new()),
    });
    let mut dispatcher = Dispatcher::new(config, clock, lanes.clone(), shared).unwrap();

    assert_eq!(dispatcher.tick().unwrap(), [id]);
    dispatcher.settle();
    assert_eq!(
        store.ticket(id).unwrap().host_mark.as_deref(),
        Some("far-host")
    );
    assert_eq!(*lanes.ran_on.lock().unwrap(), ["far-host"]);
}

#[test]
fn an_outside_issues_host_label_is_refused_on_an_only_marked_host() {
    let (config, _dir) = far_config("label-outside");
    let clock = fake_clock();
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let id = import(&store, &config, "stranger");
    let shared = Arc::new(Shared::new(4));
    let _peer = connect_far(&shared);
    let mut dispatcher = Dispatcher::new(config, clock, Arc::new(Failing), shared).unwrap();

    dispatcher.tick().unwrap();
    dispatcher.settle();
    assert_eq!(store.ticket(id).unwrap().host_mark, None);
    assert_eq!(
        store.host_labels(id).unwrap().why,
        Some(format!(
            "far-host takes only marked tickets, and {id}'s text came from outside the team"
        ))
    );
}

/// The dispatcher lists what tickets ask and then answers each: what lands
/// between the two stands.
#[test]
fn a_mark_clear_or_label_change_after_the_list_is_read_stands() {
    let (config, _dir) = far_config("label-stale");
    let clock = fake_clock();
    let mut store = Store::open(&config.database, clock.clone()).unwrap();
    let host = config
        .hosts
        .keys()
        .find(|h| *h != "far-host")
        .unwrap()
        .clone();
    store.set_caller(Some("admin"));
    let ids: Vec<TicketId> = ["marked", "cleared", "removed", "doubled"]
        .map(|name| {
            let id = ticket(&store, name, &[]).id;
            store.label(id, "host:far-host", false).unwrap();
            id
        })
        .to_vec();
    let dispatcher =
        Dispatcher::new(config, clock, Arc::new(Failing), Arc::new(Shared::new(4))).unwrap();
    let asks = dispatcher.store.host_asks(|_| false).unwrap();
    assert_eq!(asks.len(), 4);

    store.set_host_mark(ids[0], Some(&host), "admin").unwrap();
    store.set_host_mark(ids[1], Some(&host), "admin").unwrap();
    store.set_host_mark(ids[1], None, "admin").unwrap();
    store.label(ids[2], "host:far-host", true).unwrap();
    store.label(ids[3], "host:other", false).unwrap();
    for ask in asks {
        dispatcher.answer(ask).unwrap();
    }

    let marks: Vec<Option<String>> = ids
        .iter()
        .map(|id| store.ticket(*id).unwrap().host_mark)
        .collect();
    assert_eq!(marks, [Some(host), None, None, None]);
}
