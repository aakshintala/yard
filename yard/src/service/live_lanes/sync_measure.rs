//! Diagnostic measurement of an idle issue sync.

use super::*;
use crate::store::{NewTicket, Published, TicketKind};
use crate::types::{IssueNumber, Tier};

const REPO: &str = "example/widgets";

#[test]
#[ignore = "manual CPU measurement"]
fn idle_issue_sync_cpu_parts() {
    // Enable the test store's fresh-database template before opening it.
    let _ = crate::store::testing::store();
    let dir = crate::testing::temp_path("idle-sync-cpu");
    std::fs::create_dir_all(&dir).unwrap();
    crate::testing::remove_at_exit(&dir);
    let config = Config::parse(&crate::config::testing::full("yard.db"), &dir).unwrap();
    let clock = || Arc::new(SystemClock) as Arc<dyn crate::ports::clock::Clock>;
    let store = Store::open_configured(&config, clock()).unwrap();
    for n in 0..400 {
        let title = format!("Issue {n}");
        let body = "A seeded issue body.".to_string();
        let id = store
            .new_ticket(&NewTicket {
                github_issue: Some(IssueNumber(n + 1)),
                repo: REPO.to_string(),
                title: title.clone(),
                body: body.clone(),
                kind: TicketKind::Task,
                internal: false,
                blocked_by: Vec::new(),
                tier: Tier::default(),
            })
            .unwrap()
            .id;
        store
            .set_published(
                id,
                &Published {
                    title,
                    body,
                    labels: vec![],
                    milestone: None,
                },
            )
            .unwrap();
        if n % 2 == 0 {
            store.close_ticket(id).unwrap();
        }
    }
    let lanes = LiveLanes {
        config: config.into(),
        yard: PathBuf::from("yard"),
        workers: Arc::new(Workers::default()),
        tokens: TokenCache::default(),
        lane_tokens: LaneTokens::default(),
    };
    let shared = Shared::new(1);
    let idle = Arc::new(std::sync::Mutex::new(super::sync_idle::Idle::default()));
    {
        let mut gate = idle.lock().unwrap();
        let version = gate.observe(lanes.config.get()).unwrap();
        gate.run(false, || Ok::<_, ()>(version), || Ok(true))
            .unwrap();
    }
    shared
        .issue_sync_idle
        .lock()
        .unwrap()
        .insert(REPO.to_string(), idle);
    let start = crate::cpu_time::thread().unwrap();
    for _ in 0..20 {
        lanes.sync_issues(REPO, false, &shared).unwrap();
    }
    let elapsed = crate::cpu_time::thread().unwrap() - start;
    eprintln!("400 linked tickets (200 closed), 20 idle sync calls: thread CPU total={elapsed:?}");
}
