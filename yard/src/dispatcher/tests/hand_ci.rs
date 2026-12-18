//! The tick reads each `ci_verdict` repo's hand PRs once a minute
//! (ci-throughput.md section 1, "Which PRs get `yard/ci`").

use super::*;
use crate::config::CiVerdict;
use crate::dispatcher::hand_ci::HAND_CI_EVERY;
use crate::ports::clock::fake::FakeClock;

/// Notes each repo it is asked to post hand PRs' verdicts for.
struct RecordingLanes {
    asked: Mutex<Vec<String>>,
}

impl Lanes for RecordingLanes {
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

    fn hand_verdicts(
        &self,
        _: &Store,
        _: &crate::conductor::settings::Settings<'_>,
        repo: &str,
    ) -> Result<Vec<crate::conductor::HandVerdict>, ConductorError> {
        self.asked.lock().unwrap().push(repo.to_string());
        Ok(Vec::new())
    }
}

#[test]
fn the_tick_reads_hand_prs_of_ci_verdict_repos_once_a_minute() {
    let (mut config, _dir) = config("hand-ci");
    // One repo sets ci_verdict; a copy of it does not.
    let (with, without) = ("example/widgets".to_string(), "example/other".to_string());
    let mut repo = config.repos[&with].clone();
    repo.ci_verdict = Some(CiVerdict::Strict);
    config.repos.insert(with.clone(), repo.clone());
    repo.ci_verdict = None;
    config.repos.insert(without.clone(), repo);
    let clock = Arc::new(FakeClock::new(Timestamp(1_000_000)));
    let _store = Store::open(&config.database, clock.clone()).unwrap();
    let lanes = Arc::new(RecordingLanes {
        asked: Mutex::new(Vec::new()),
    });
    let mut dispatcher = Dispatcher::new(
        config,
        clock.clone(),
        lanes.clone(),
        Arc::new(Shared::new(1)),
    )
    .unwrap();
    let asked = || lanes.asked.lock().unwrap().len();

    dispatcher.tick().unwrap();
    assert_eq!(*lanes.asked.lock().unwrap(), vec![with.clone()]);

    clock.advance(HAND_CI_EVERY - Duration::from_secs(1));
    dispatcher.tick().unwrap();
    assert_eq!(asked(), 1, "read again before a minute");

    clock.advance(Duration::from_secs(1));
    dispatcher.tick().unwrap();
    assert_eq!(asked(), 2, "not read again at the deadline");
    assert!(
        lanes
            .asked
            .lock()
            .unwrap()
            .iter()
            .all(|repo| *repo != without)
    );
}
