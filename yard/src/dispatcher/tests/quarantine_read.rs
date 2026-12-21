//! The tick reads each `merge_check` repo's quarantine on main every five
//! minutes, with no merge (t-1228).

use super::*;
use crate::dispatcher::quarantine_read::QUARANTINE_READ_EVERY;
use crate::ports::clock::fake::FakeClock;

/// Main's app-folder quarantine, as the test sets it from tick to tick.
struct Main {
    app: Mutex<Vec<(String, String)>>,
}

impl Lanes for Main {
    fn pass(&self, _: TicketId, _: &Shared) -> Result<Report, ConductorError> {
        unreachable!("no ticket in this test")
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
    ) -> Result<Vec<crate::store::EventRow>, ConductorError> {
        unreachable!("no adoption in this test")
    }

    fn base_dir(&self, _: &str, dir: &str) -> Result<Vec<(String, String)>, ConductorError> {
        match dir.ends_with("/app") {
            true => Ok(self.app.lock().unwrap().clone()),
            false => Ok(Vec::new()),
        }
    }
}

#[test]
fn the_tick_refreshes_the_stale_quarantine_list_from_main_without_a_merge() {
    let (mut config, _dir) = config("quarantine-read");
    let repo = "example/widgets".to_string();
    let mut settings = config.repos[&repo].clone();
    settings.merge_check = Some("true".to_string());
    config.repos.insert(repo.clone(), settings);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let store = Store::open(&config.database, clock.clone()).unwrap();
    let lanes = Arc::new(Main {
        app: Mutex::new(vec![
            ("README".to_string(), "t-5\n".to_string()),
            ("a_test".to_string(), "t-5\nwhy\n".to_string()),
        ]),
    });
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        lanes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let listed = || {
        store
            .stale_quarantine()
            .unwrap()
            .into_iter()
            .map(|entry| (entry.path, entry.ticket))
            .collect::<Vec<_>>()
    };

    dispatcher.tick().unwrap();
    assert_eq!(
        listed(),
        vec![(
            "yard/scripts/quarantine/app/a_test".to_string(),
            TicketId(5)
        )]
    );

    // Main repoints the entry; nothing is read before the interval.
    *lanes.app.lock().unwrap() = vec![("a_test".to_string(), "t-6\n".to_string())];
    clock.advance(QUARANTINE_READ_EVERY - Duration::from_secs(1));
    dispatcher.tick().unwrap();
    assert_eq!(listed()[0].1, TicketId(5));

    clock.advance(Duration::from_secs(1));
    dispatcher.tick().unwrap();
    assert_eq!(listed()[0].1, TicketId(6));

    // Main deletes it: it leaves the list.
    lanes.app.lock().unwrap().clear();
    clock.advance(QUARANTINE_READ_EVERY);
    dispatcher.tick().unwrap();
    assert!(listed().is_empty());
}
