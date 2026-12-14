//! A host whose worker yardd refused is down for that reason, and its
//! host-down alert says so (D-719-1, t-719).

use super::*;
use crate::ports::job_runner::remote::WorkerSent;

#[test]
fn the_host_down_alert_names_why_the_worker_was_refused() {
    use crate::service::hosts::alert_down;
    let dir = temp_dir("host-card-refused");
    let shared = Arc::new(Shared::new(1));
    let (config, _) = listen(&dir, shared.clone());
    let store = Store::open(&config.database, Arc::new(SystemClock)).unwrap();
    let ticket = store
        .new_ticket(&NewTicket {
            github_issue: None,
            repo: "example/widgets".to_string(),
            title: "Work".to_string(),
            body: String::new(),
            kind: TicketKind::Task,
            internal: false,
            blocked_by: Vec::new(),
            tier: Tier::Normal,
        })
        .unwrap()
        .id;
    let placed = serde_json::json!({"host": "lane-host"});
    store
        .append_event(ticket, crate::dispatcher::PLACED, &placed)
        .unwrap();
    let why = "worker build 170a8577 speaks protocol 0; yardd 1232c6ff needs 1: upgrade the worker";
    shared.workers.note_sent(
        "lane-host",
        WorkerSent {
            refused: Some(why.to_string()),
            ..WorkerSent::default()
        },
    );
    let now = shared.workers.started() + config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, now);
    let root = store.open_card("host lane-host").unwrap().expect("a card");
    let body = store.post(root).unwrap().body;
    assert!(body.contains(&format!("Refused: {why}")), "{body}");
    assert!(
        body.contains("Its worker was refused: worker build"),
        "{body}"
    );
}
