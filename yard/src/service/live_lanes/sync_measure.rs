//! Diagnostic measurement of an idle issue sync.

use super::*;
use crate::store::{NewPost, NewTicket, PostKind, Published, TicketKind};
use crate::types::{IssueNumber, TicketId, Tier};

const REPO: &str = "example/widgets";
const TICKETS: i64 = 3_020;
const OPEN: i64 = 20;

/// The CPU of 20 syncs of a store where no ticket's published text changes:
/// first with nothing written between them, then with a post on a ticket
/// committed before each, as on a busy store.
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
    for n in 0..TICKETS {
        let title = format!("Issue {n}");
        let body = "A seeded issue body. ".repeat(150);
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
        if n >= OPEN {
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
    // The full comparison after a start, and the pass its own writes wake.
    for _ in 0..2 {
        lanes.sync_issues(REPO, false, &shared).unwrap();
    }
    for unrelated in [false, true] {
        let mut elapsed = std::time::Duration::ZERO;
        for _ in 0..20 {
            if unrelated {
                store
                    .new_post(&NewPost {
                        sender: "surveyor".into(),
                        addressee: Some("owner".into()),
                        kind: PostKind::Post,
                        ticket: Some(TicketId(1)),
                        reply_to: None,
                        body: "Unrelated update".into(),
                    })
                    .unwrap();
            }
            let start = crate::cpu_time::thread().unwrap();
            lanes.sync_issues(REPO, false, &shared).unwrap();
            elapsed += crate::cpu_time::thread().unwrap() - start;
        }
        eprintln!(
            "{TICKETS} linked tickets ({OPEN} open), 20 idle sync calls, \
             unrelated commit before each: {unrelated}: thread CPU total={elapsed:?}"
        );
    }
}
