//! A real yardd started in the middle of a deploy (worker.md section 9a,
//! t-1387), with its worker, the fake GitHub and the stand-in model of
//! `pass.rs`: until the updater's result confirms the deploy it answers and
//! does nothing else, and then everything it held goes on.
//!
//! Edit it for: a case for what a yardd in a deploy may or may not do.

use crate::StoreConfig;
use std::fs;
use std::process::Output;
use std::sync::Arc;

use yard::config::Config;
use yard::ports::clock::SystemClock;
use yard::store::{ActivationState, DeployStep, NewPost, PostKind, Store, TicketState};
use yard::types::IssueNumber;

use super::github;
use super::hermetic;
use super::pass::{Held, Model, Pass};

/// The exit code of a command refused because a deploy is not confirmed.
const DEPLOYING: i32 = 30;

/// How far yardd's ticks, one a second, must go on while it is unconfirmed.
pub const TICKED_MS: i64 = 6_000;

/// What every role shares, in the example's `[roles]`.
const ROLES: &str = r#"
[roles]
standup_chair = "surveyor"
authority = "authority.md"
auto_mode_rules = "auto-mode.json"
"#;

/// The example's `[roles]`, which [`ROLES`] replaces.
const EXAMPLES: &str = "\n[roles]\nstandup_chair = \"surveyor\"\n";

/// The example's table of flywheel, which [`FLYWHEEL`]'s file replaces.
const TABLE: &str = "\n[roles.flywheel]\nactivations = false\nratifier = \"surveyor\"\n";

/// The role flywheel, which a post to it activates.
const FLYWHEEL: &str = r#"charter = "roles.d/flywheel.md"
model = { model = "model-a", family = "family-a" }
max_tokens_per_day = 1000000
improve_every_hours = 0
"#;

/// A rig, not started, whose yardd runs the role `flywheel` and whose `held`
/// job waits at the gate.
pub fn with_role(name: &str, held: Held) -> Pass {
    let mut pass = Pass::new(name, held, Model::default());
    let root = pass.rig.yard.root.path().to_path_buf();
    let rules = r#"{"autoMode":{"environment":["RULES-ENV"],"allow":["RULES-ALLOW"]}}"#;
    fs::create_dir_all(root.join("roles.d")).unwrap();
    for (file, text) in [
        ("roles.d/flywheel.toml", FLYWHEEL),
        (
            "roles.d/flywheel.md",
            "# Flywheel\n\n## May decide\n\n- Order.\n",
        ),
        ("authority.md", "## Kept for the owner\n\n- Credentials.\n"),
        ("auto-mode.json", rules),
    ] {
        fs::write(root.join(file), text).unwrap();
    }
    pass.rig.yard.edit_config(|text| {
        assert!(text.contains(EXAMPLES) && text.contains(TABLE));
        text.replacen(EXAMPLES, ROLES, 1).replacen(TABLE, "\n", 1)
    });
    // A role ask queues its activation at once, not at the example config's
    // fifteen-minute sweep.
    pass.rig.yard.edit_config(|text| {
        assert!(text.contains("sweep_minutes = 15"));
        text.replacen("sweep_minutes = 15", "sweep_minutes = 0", 1)
    });
    pass
}

/// The requests that changed something on GitHub: every one but a read and
/// the exchange of an App's key for its token.
pub fn writes(pass: &Pass) -> Vec<String> {
    let mut seen = pass.code_host.seen();
    seen.retain(|line| !line.starts_with("GET ") && !line.contains("/access_tokens "));
    seen
}

/// `yard <args>` against the running yardd, as admin.
pub fn yard(pass: &Pass, args: &[&str]) -> Output {
    hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .arg("--config")
        .arg(pass.rig.yard.root.join("yard.toml"))
        .args(args)
        .output()
        .unwrap()
}

/// When yardd last ticked, in ms; 0 before its first tick.
pub fn ticked(pass: &Pass) -> i64 {
    rusqlite::Connection::open(&pass.rig.yard.config.database)
        .unwrap()
        .query_row(
            "SELECT COALESCE(MAX(last_seen_at), 0) FROM yardd_runs WHERE first_tick_at IS NOT NULL",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

/// The updater's result for the request `id`: `action` ended as `outcome`.
pub fn answered(id: &str, action: &str, outcome: &str) -> String {
    format!(
        r#"{{"id":"{id}","action":"{action}","commit":null,"outcome":"{outcome}","reason":"","running":"abc123","from":1,"to":2}}"#
    )
}

/// Let yardd tick on for a while.
pub fn tick_on(pass: &Pass) {
    let from = ticked(pass).max(pass.rig.yard.store().now().0);
    pass.wait("yardd to tick on", || ticked(pass) >= from + TICKED_MS);
}

#[test]
fn a_yardd_started_in_a_deploy_only_answers_until_the_result_says_installed() {
    let mut pass = with_role("deploy", Held::Nothing);
    pass.open();
    let ticket = pass.ticket();
    // The configured store queues the activation a post makes due. It is
    // closed before yardd starts, which must be its only writer.
    let config = Config::load(&pass.rig.yard.root.join("yard.toml")).unwrap();
    let store = Store::open_configured(&config, Arc::new(SystemClock)).unwrap();
    let post = NewPost {
        sender: "surveyor".into(),
        addressee: Some("flywheel".into()),
        kind: PostKind::Post,
        ticket: None,
        reply_to: None,
        body: "Look at this.".into(),
    };
    store.new_post(&post).unwrap();
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
    let keep = store.deploy_request(deploy.id).unwrap().unwrap();
    drop(store);
    let store = pass.rig.yard.store();
    let states = || -> Vec<ActivationState> {
        let rows = store.activations(None, None).unwrap();
        rows.iter().map(|row| row.state).collect()
    };
    assert_eq!(states(), [ActivationState::Queued]);

    let events = pass.names(ticket);

    let result = pass.rig.yard.root.join("result.json");
    pass.rig
        .yard
        .start_with(&[("YARD_TEST_UPDATE_RESULT", &result)]);
    pass.rig.start_runner();
    pass.rig.start_worker();
    pass.rig.wait_registered();

    // It answers a read, refuses a post, and refuses to order the worker.
    let read = yard(&pass, &["ticket", "list"]);
    assert!(read.status.success(), "{read:?}\n{}", pass.logs());
    let posted = yard(
        &pass,
        &[
            "post",
            "--from",
            "surveyor",
            "--ask",
            "flywheel",
            "--kind",
            "post",
            "--text",
            "And this.",
        ],
    );
    assert_eq!(
        posted.status.code(),
        Some(DEPLOYING),
        "{posted:?}\n{}",
        pass.logs()
    );
    for refused in [&["restart", "workers"][..], &["run", &ticket.to_string()]] {
        let answer = yard(&pass, refused);
        let said = String::from_utf8_lossy(&answer.stderr).into_owned();
        assert_eq!(answer.status.code(), Some(DEPLOYING), "{refused:?}: {said}");
        assert!(said.contains(&deploy.name()), "{refused:?}: {said}");
    }

    // With its worker connected it ticks on, and starts and writes nothing.
    tick_on(&pass);
    let report = || pass.report(ticket);
    assert!(pass.rig.jobs_of(ticket).is_empty(), "{}", report());
    assert_eq!(pass.names(ticket), events, "{}", report());
    let waiting = states();
    assert!(
        waiting
            .iter()
            .all(|state| *state == ActivationState::Queued),
        "{waiting:?}\n{}",
        report()
    );
    assert_eq!(writes(&pass), Vec::<String>::new(), "{}", report());
    let remote = pass.code_host.state().remote().to_path_buf();
    let branches = github::git(&remote, &["for-each-ref", "--format=%(refname)"]);
    assert_eq!(branches.unwrap().trim(), "refs/heads/main");
    assert!(store.live_tokens().unwrap().is_empty());

    // The updater kept the build: the ticket merges and the role runs.
    fs::write(&result, answered(&keep, "keep", "installed")).unwrap();
    assert_eq!(pass.settle(ticket), "merged", "{}", report());
    assert_eq!(pass.code_host.pulls().len(), 1);
    assert!(!writes(&pass).is_empty());
    pass.wait("the activation to start", || {
        states()
            .iter()
            .any(|state| *state != ActivationState::Queued)
    });
}

/// A refused close changes neither the ticket nor its issue; the caller can
/// retry after the deploy is kept.
#[test]
fn a_ticket_close_waits_for_the_deploy_to_be_kept_before_changing_store_or_issue() {
    let mut pass = Pass::new("deploy-close", Held::Nothing, Model::default());
    let (title, body) = ("Build the widget", "It should hold three items.");
    let issue = pass.code_host.file_issue(title, body);
    let ticket = pass.ticket_with(Some(IssueNumber(issue)));
    let store = pass.rig.yard.store();
    store
        .pause_as_owner("Keep the ticket available for a manual close.")
        .unwrap();
    let deploy = store.begin_deploy("abc123", &[]).unwrap().unwrap();
    store.deploy_step(deploy.id, DeployStep::Workers).unwrap();
    let keep = store.deploy_request(deploy.id).unwrap().unwrap();

    let result = pass.rig.yard.root.join("result.json");
    pass.rig
        .yard
        .start_with(&[("YARD_TEST_UPDATE_RESULT", &result)]);
    pass.rig.start_runner();
    pass.rig.start_worker();
    pass.rig.wait_registered();

    let id = ticket.to_string();
    let close = ["ticket", "close", &id, "--note", "Not wanted."];
    let closed = yard(&pass, &close);
    assert_eq!(
        closed.status.code(),
        Some(DEPLOYING),
        "{closed:?}\n{}",
        pass.logs()
    );
    let state = || store.ticket(ticket).unwrap().state;
    assert_eq!(state(), TicketState::Open);

    tick_on(&pass);
    assert!(pass.code_host.issue_open(issue), "{}", pass.report(ticket));
    assert_eq!(writes(&pass), Vec::<String>::new());

    fs::write(&result, answered(&keep, "keep", "installed")).unwrap();
    pass.wait("the deploy to be kept", || {
        rusqlite::Connection::open(&pass.rig.yard.config.database)
            .unwrap()
            .query_row(
                "SELECT confirmed_at IS NOT NULL FROM deploys WHERE id = ?1",
                [deploy.id],
                |row| row.get::<_, bool>(0),
            )
            .unwrap()
    });
    let closed = yard(&pass, &close);
    assert!(closed.status.success(), "{closed:?}\n{}", pass.logs());
    pass.wait("the issue to close", || !pass.code_host.issue_open(issue));
    assert_eq!(state(), TicketState::Closed);
}
