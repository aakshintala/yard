//! `yard/ci` on the open PRs no ticket owns, for each repo with
//! `ci_verdict` (`docs/design/ci-throughput.md`, section 1, "Which PRs get
//! `yard/ci`"): read every [`HAND_CI_EVERY`] on the tick.
//!
//! Holds: `read_hand_prs` and when each repo was last read.
//!
//! Edit it for: How often the hand PRs are read.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use super::Dispatcher;
use crate::conductor::settings::Settings;

/// How often each repo's open PRs are read for `yard/ci`.
pub(crate) const HAND_CI_EVERY: Duration = Duration::from_secs(60);

/// When each repo's hand PRs were last read, on the clock's monotonic
/// reading.
pub(crate) type HandReads = HashMap<String, Duration>;

impl Dispatcher {
    /// Post `yard/ci` on each repo's open PRs no ticket owns, for each repo
    /// with `ci_verdict` whose read is due. A read that fails is named and
    /// read again when next due: nothing is posted from it.
    pub(super) fn read_hand_prs(&mut self) {
        let now = self.clock.monotonic();
        let due: Vec<String> = self
            .config
            .repos
            .iter()
            .filter(|(repo, settings)| {
                !settings.access_only
                    && settings.ci_verdict.is_some()
                    && self
                        .hand_reads
                        .get(*repo)
                        .is_none_or(|last| now >= *last + HAND_CI_EVERY)
            })
            .map(|(repo, _)| repo.clone())
            .collect();
        if due.is_empty() {
            return;
        }
        let config = Arc::new(self.config.clone());
        for repo in due {
            self.hand_reads.insert(repo.clone(), now);
            let settings = Settings::new(config.clone(), &repo);
            match self.lanes.hand_verdicts(&self.store, &settings, &repo) {
                Ok(posted) => {
                    for verdict in posted {
                        eprintln!(
                            "yardd: yard/ci {} on {repo} PR #{} at {}",
                            verdict.state, verdict.pr.0, verdict.head
                        );
                    }
                }
                Err(error) => eprintln!("yardd: posting yard/ci on {repo}'s hand PRs: {error}"),
            }
        }
    }
}
