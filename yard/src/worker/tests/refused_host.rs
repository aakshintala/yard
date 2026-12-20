//! A host whose worker yardd refused is down for that reason, and its
//! host-down alert says so (D-719-1, t-719).

use super::*;
use crate::ports::job_runner::remote::WorkerSent;

/// A store with a ticket placed on `lane-host`, and the worker's shared state.
fn placed_on_lane_host(name: &str) -> (Store, Arc<Shared>, Config) {
    let dir = temp_dir(name);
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
    (store, shared, config)
}

#[test]
fn the_host_down_alert_names_why_the_worker_was_refused() {
    use crate::service::hosts::alert_down;
    let (store, shared, config) = placed_on_lane_host("host-card-refused");
    let why = "worker build 170a8577 (0.1.0+170a8577aaaa) is not yardd's 1232c6ff (0.1.0+1232c6ffbbbb): upgrade the worker";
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
    let post = store.post(root).unwrap();
    let body = format!("{}\n{}", post.body, post.detail.unwrap_or_default());
    assert!(body.contains(&format!("Refused: {why}")), "{body}");
    assert!(
        body.contains("Its worker was refused: worker build"),
        "{body}"
    );
}

/// A refusal that arrives after the host-down card opened (or a card that
/// outlived a restart) reaches the card's thread, once.
#[test]
fn a_refusal_after_the_alert_opened_reaches_the_card() {
    use crate::service::hosts::alert_down;
    let (store, shared, config) = placed_on_lane_host("host-card-refused-late");
    let now = shared.workers.started() + config.service.host_alert_secs as i64 * 1000;
    alert_down(&store, &config, &shared, now);
    let root = store.open_card("host lane-host").unwrap().expect("a card");
    assert!(!store.post(root).unwrap().body.contains("refused"));
    let why = "worker build 170a8577 (0.1.0+170a8577aaaa) is not yardd's 1232c6ff (0.1.0+1232c6ffbbbb): upgrade the worker";
    shared.workers.note_sent(
        "lane-host",
        WorkerSent {
            refused: Some(why.to_string()),
            ..WorkerSent::default()
        },
    );
    alert_down(&store, &config, &shared, now + 1000);
    alert_down(&store, &config, &shared, now + 2000);
    let told: Vec<_> = store
        .topic(root)
        .unwrap()
        .replies
        .into_iter()
        .filter(|post| post.body.contains(why))
        .collect();
    assert_eq!(told.len(), 1, "{told:?}");
}
