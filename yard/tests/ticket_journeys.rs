//! Real command-line ticket journeys through a running yardd.
//!
//! Each test reads back the change to catch work that would otherwise stall
//! or start incorrectly. Edit it for a whole ticket-command journey.

use crate::hermetic;
use crate::restarts::harness::Yard;

fn command(yard: &Yard, args: &[&str]) -> String {
    let out = hermetic::command(env!("CARGO_BIN_EXE_yard"))
        .env("YARD_CONFIG", yard.root.join("yard.toml"))
        .args(args)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        out.status.success(),
        "yard {args:?}: {text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    text
}

fn configured(name: &str) -> Yard {
    Yard::new(name, 1, |text| {
        // These journeys act on newly filed tickets, not on dispatched jobs.
        assert!(text.contains("lanes = 2\n"));
        text.replace("lanes = 2\n", "lanes = 0\n").replace(
            "[repos]\n\n",
            "[repos.\"example/widgets\"]\nbase_branch = \"main\"\nrole = \"flywheel\"\ncheck = \"true\"\n\n",
        )
    })
}

fn file(yard: &Yard) {
    command(
        yard,
        &[
            "ticket",
            "new",
            "--repo",
            "example/widgets",
            "--title",
            "Build a widget",
            "--summary",
            "The widget is missing",
            "--as-is",
        ],
    );
}

#[test]
fn a_filed_ticket_can_be_read_back() {
    let mut yard = configured("journey-file");
    yard.start();
    file(&yard);
    let shown = command(&yard, &["ticket", "show", "t-1"]);
    assert!(shown.contains("Build a widget"), "{shown}");
    assert!(shown.contains("The widget is missing"), "{shown}");
}

#[test]
fn an_edited_ticket_can_be_read_back() {
    let mut yard = configured("journey-edit");
    yard.start();
    file(&yard);
    command(
        &yard,
        &[
            "ticket",
            "edit",
            "t-1",
            "--summary",
            "The widget now holds three items",
        ],
    );
    let shown = command(&yard, &["ticket", "show", "t-1"]);
    assert!(
        shown.contains("The widget now holds three items"),
        "{shown}"
    );
}

#[test]
fn a_held_ticket_can_be_read_back() {
    let mut yard = configured("journey-hold");
    yard.start();
    file(&yard);
    command(&yard, &["ticket", "hold", "t-1", "--issue", "41"]);
    let shown = command(&yard, &["ticket", "show", "t-1"]);
    assert!(shown.contains("held until issue #41 closes"), "{shown}");
}

fn stopped(yard: &Yard) {
    use yard::store::{NewTicket, TicketKind};
    use yard::types::Tier;
    let store = yard.store().with_routing(yard.config.park_routing());
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".into(),
            title: "Stopped widget".into(),
            body: "The widget needs work.".into(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    store.append_event(ticket, "parked", &serde_json::json!({"step":"build", "reason":"job_failed", "seen":"build failed", "logs":[]})).unwrap();
}

#[test]
fn a_restarted_ticket_is_no_longer_stopped() {
    let mut yard = Yard::new("journey-restart", 1, |text| text);
    stopped(&yard);
    yard.start();
    command(
        &yard,
        &[
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--why",
            "Try the build again",
        ],
    );
    let shown = command(&yard, &["events", "t-1"]);
    assert!(shown.contains("unparked"), "{shown}");
}

#[test]
fn a_ruling_on_a_stopped_ticket_can_be_read_back() {
    let mut yard = Yard::new("journey-ruling", 1, |text| text);
    stopped(&yard);
    yard.start();
    command(
        &yard,
        &[
            "unpark",
            "t-1",
            "--by",
            "surveyor",
            "--ruling",
            "Keep the smaller widget",
        ],
    );
    let shown = command(&yard, &["read", "--decisions", "--ticket", "t-1"]);
    assert!(shown.contains("Keep the smaller widget"), "{shown}");
}

#[test]
fn a_role_reads_replies_and_gets_the_owners_answer_in_the_thread() {
    use crate::restarts::signed_answer::{Passkey, post};
    use serde_json::json;

    let mut yard = Yard::new("journey-thread", 1, |text| text);
    yard.console =
        "origin = \"http://localhost\"\nrp_id = \"localhost\"\nsigned_writes = false\n".into();
    yard.edit_config(|text| text);
    yard.start();
    let base = format!("http://{}", yard.listen());
    let enrolled = command(&yard, &["owner", "enroll", "--label", "phone"]);
    let code = enrolled.lines().next().unwrap().trim();
    let phone = Passkey::new();
    let (status, _, options) = post(
        &base,
        "",
        "/auth/enrol/options",
        &json!({"code": code}).to_string(),
        None,
    );
    assert_eq!(status, 200, "{options}");
    let (status, _, answer) = post(
        &base,
        "",
        "/auth/enrol",
        &json!({"code": code, "credential": phone.create(&options)}).to_string(),
        None,
    );
    assert_eq!(status, 200, "{answer}");
    let (status, _, options) = post(&base, "", "/auth/login/options", "{}", None);
    assert_eq!(status, 200, "{options}");
    let (status, session, answer) = post(
        &base,
        "",
        "/auth/login",
        &json!({"credential": phone.assert(&options)}).to_string(),
        None,
    );
    assert_eq!(status, 200, "{answer}");
    let question = r#"{"topic":"capacity","keep_list":false,"title":"How many?","context":[],"options":[{"key":"A","label":"Three","recommended":true,"body":["Keep three items."]}],"recommendation":"A."}"#;
    let root = command(
        &yard,
        &[
            "post", "--from", "surveyor", "--to", "owner", "--kind", "question", "--text", question,
        ],
    );
    let root = root.trim();
    let (status, _, response) = post(
        &base,
        &session,
        &format!("/api/topics/{root}/reply"),
        &json!({"text":"What is the capacity?"}).to_string(),
        None,
    );
    assert_eq!(status, 200, "{response}");
    let shown = command(&yard, &["read", "--topic", root]);
    assert!(shown.contains("What is the capacity?"), "{shown}");
    command(
        &yard,
        &[
            "post",
            "--from",
            "surveyor",
            "--to",
            "owner",
            "--kind",
            "post",
            "--reply-to",
            root,
            "--text",
            "I am checking the capacity.",
        ],
    );
    let question_id = root.trim_start_matches("P-");
    let (status, _, answer) = post(
        &base,
        &session,
        &format!("/api/questions/{question_id}/answer"),
        &json!({"option":"A", "text":"Three items, please."}).to_string(),
        None,
    );
    assert_eq!(status, 200, "{answer}");
    let shown = command(&yard, &["read", "--topic", root]);
    for words in [
        "I am checking the capacity.",
        "How many?",
        "Three items, please.",
    ] {
        assert!(shown.contains(words), "missing {words:?}: {shown}");
    }
}
