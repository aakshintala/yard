//! Access-only status never presents retained main or release state as current.

use super::*;
use crate::StoreConfig;
use crate::config::Config;
use crate::ports::clock::{Clock, fake::FakeClock};
use crate::types::Timestamp;

#[test]
fn ticket_creation_refuses_access_only_before_writing() {
    let dir = crate::testing::TempDir::new("ticket", "access-only");
    let mut config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    config.repos.get_mut("example/widgets").unwrap().access_only = true;
    let store =
        Store::open_configured(&config, Arc::new(crate::ports::clock::SystemClock)).unwrap();
    let command = crate::cli::Cli::try_parse_from([
        "yard",
        "ticket",
        "new",
        "--repo",
        "example/widgets",
        "--title",
        "No automation",
        "--summary",
        "Access-only repos refuse ticket creation.",
    ])
    .unwrap()
    .command;
    let error = crate::cli::execute_store(&command, &store, &config, &mut std::io::empty())
        .unwrap_err()
        .to_string();
    assert!(
        error.contains("example/widgets") && error.contains("access_only"),
        "{error}"
    );
    assert!(store.open_tickets().unwrap().is_empty());
    let github = crate::ports::github::fake::FakeCodeHost::new();
    let import = crate::cli::ImportCommand::Github {
        repo: "example/widgets".into(),
        parks: None,
        dry_run: false,
        by: None,
    };
    let error =
        crate::cli::import_command(&import, &store, &config, &github, &mut std::io::empty())
            .unwrap_err()
            .to_string();
    assert!(
        error.contains("example/widgets") && error.contains("access_only"),
        "{error}"
    );
    assert!(store.open_tickets().unwrap().is_empty());
}

#[test]
fn a_role_still_gets_a_scoped_token_for_access_only() {
    use crate::ports::github::live::{
        TokenCache,
        stub::{Stub, reply},
        tests::key_file,
    };
    let stub = Stub::start(vec![
        reply(
            "GET /repos/example/widgets/installation",
            200,
            r#"{"id":42,"app_slug":"agents", "permissions": {"contents": "write"}}"#,
        ),
        reply(
            "POST /app/installations/42/access_tokens",
            201,
            r#"{"token":"ghs_access","expires_at":"2026-12-01T13:00:00Z", "permissions": {"metadata": "read"}}"#,
        ),
    ]);
    let dir = crate::testing::TempDir::new("token", "access-only");
    let key = key_file("access-only-role");
    let text = crate::config::testing::full("yard.db")
        .replacen(
            "api = \"https://api.github.com\"",
            &format!("api = {:?}", stub.url),
            1,
        )
        .replacen("\"keys/agents.pem\"", &format!("{key:?}"), 1);
    let mut config = Config::parse(&text, dir.path()).unwrap();
    config.repos.get_mut("example/widgets").unwrap().access_only = true;
    let output = gh_token(
        &config,
        &actor::Actor::Identity("role:flywheel".into()),
        "example/widgets",
        false,
        false,
        &TokenCache::default(),
    )
    .unwrap();
    assert_eq!(output.text, "ghs_access");
    let requests = stub.sent();
    assert_eq!(requests.len(), 2);
    let sent: serde_json::Value = serde_json::from_str(&requests[1].body).unwrap();
    assert_eq!(sent["repositories"], json!(["widgets"]));
    assert_eq!(sent["permissions"]["contents"], "write");
}

#[test]
fn status_omits_automation_state_but_keeps_existing_tickets() {
    let dir = crate::testing::TempDir::new("status", "access-only");
    let mut config = Config::parse(&crate::config::testing::full("yard.db"), dir.path()).unwrap();
    let repo = "example/widgets";
    config.repos.get_mut(repo).unwrap().access_only = true;
    let clock: Arc<dyn Clock> = Arc::new(FakeClock::new(Timestamp(1000)));
    let store = Store::open_configured(&config, clock.clone()).unwrap();
    store.record_main(repo, true).unwrap();
    let shared = Shared::new(1);
    shared.lock().red.insert(repo.into());
    shared
        .lock()
        .release
        .insert(repo.into(), crate::service::hold::Release::Green);
    let (value, text) = status(&config, &clock, &shared).unwrap();
    assert_eq!(value["access_only_repos"], json!([repo]));
    assert_eq!(value["red"], json!([]));
    assert_eq!(value["release"], json!([]));
    assert_eq!(text.matches("example/widgets: access only").count(), 1);
    assert!(!text.contains("repo example/widgets:"));
    assert_eq!(value["open_prs"], json!([]));
    assert!(value["work_in_progress"]["repos"].get(repo).is_none());
    let id = store
        .new_ticket(&crate::store::testing::new_ticket("kept", &[]))
        .unwrap()
        .id;
    let (value, _) = status(&config, &clock, &shared).unwrap();
    assert_eq!(value["work_in_progress"]["repos"][repo], 0);
    assert_eq!(store.open_tickets().unwrap()[0].id, id);
}
