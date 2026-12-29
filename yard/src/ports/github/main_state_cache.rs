//! Main's state (CI, failed checks and head), one reading per repo and base
//! branch shared between ticket passes for up to [`MAX_AGE`]. Nothing that
//! decides a merge reads it.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::{BaseCi, Check, CommitSha, GitHub};
use crate::ports::PortError;

/// The oldest reading a caller is given.
const MAX_AGE: Duration = Duration::from_secs(60);

/// Main as one read found it. `failed` and `head` are empty while `ci` is
/// green: they are not asked for then.
#[derive(Clone, Debug)]
pub struct BaseReading {
    pub ci: BaseCi,
    pub failed: Vec<Check>,
    pub head: Option<CommitSha>,
}

/// One branch's reading, with the repo's drop count and the time it was made.
type Branch = Arc<Mutex<Option<(u64, Duration, BaseReading)>>>;

/// One repo's readings. `drops` counts [`MainStateCache::forget`]: a reading
/// made under an earlier count, or in flight across one, is made again.
#[derive(Default)]
struct Repo {
    drops: u64,
    /// Held while its branch is read, so callers that need it at once make
    /// one request set. Never removed, so a drop does not give a later caller
    /// a second lock to read under.
    branches: HashMap<String, Branch>,
}

#[derive(Default)]
pub struct MainStateCache(Mutex<HashMap<String, Repo>>);

impl MainStateCache {
    fn repos(&self) -> MutexGuard<'_, HashMap<String, Repo>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn drops(&self, repo: &str) -> u64 {
        self.repos().get(repo).map_or(0, |repo| repo.drops)
    }

    fn read_with(
        &self,
        repo: &str,
        branch: &str,
        clock: &dyn Fn() -> Duration,
        fetch: impl Fn() -> Result<BaseReading, PortError>,
    ) -> Result<BaseReading, PortError> {
        let entry = self
            .repos()
            .entry(repo.to_string())
            .or_default()
            .branches
            .entry(branch.to_string())
            .or_default()
            .clone();
        let mut entry = entry.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            let now = clock();
            let drops = self.drops(repo);
            if let Some((under, at, reading)) = entry.as_ref()
                && *under == drops
                && now.checked_sub(*at).is_some_and(|age| age < MAX_AGE)
            {
                return Ok(reading.clone());
            }
            let reading = fetch()?;
            if drops == self.drops(repo) {
                *entry = Some((drops, now, reading.clone()));
                return Ok(reading);
            }
        }
    }

    /// Drop every reading: for [`super::fake`], whose tests change main
    /// without advancing the clock.
    pub(super) fn forget_all(&self) {
        let mut repos = self.repos();
        for repo in repos.values_mut() {
            repo.drops = repo.drops.wrapping_add(1);
        }
    }

    /// [`Self::forget`] once the value returned is dropped.
    pub fn forget_after<'a>(&'a self, repo: &'a str) -> Forgetting<'a> {
        Forgetting { cache: self, repo }
    }

    /// Drop `repo`'s reading: yard has changed its main, or may have.
    pub fn forget(&self, repo: &str) {
        let mut repos = self.repos();
        let repo = repos.entry(repo.to_string()).or_default();
        repo.drops = repo.drops.wrapping_add(1);
    }
}

/// Drops a repo's reading when the call that may move its main returns,
/// however it ends.
pub struct Forgetting<'a> {
    cache: &'a MainStateCache,
    repo: &'a str,
}

impl Drop for Forgetting<'_> {
    fn drop(&mut self) {
        self.cache.forget(self.repo);
    }
}

/// Read through the host's shared cache when it supplies one.
pub fn read(
    github: &dyn GitHub,
    repo: &str,
    clock: &dyn Fn() -> Duration,
) -> Result<BaseReading, PortError> {
    match github.main_state_cache() {
        Some((cache, branch)) => cache.read_with(repo, branch, clock, || github.base_reading(repo)),
        None => github.base_reading(repo),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_reading_is_shared_per_repo_and_branch_until_it_ages_or_is_dropped() {
        let cache = MainStateCache::default();
        let (now, reads) = (Cell::new(0), Cell::new(0));
        let failing = Cell::new(true);
        let read = |repo, branch| {
            cache.read_with(repo, branch, &|| Duration::from_secs(now.get()), || {
                reads.set(reads.get() + 1);
                if failing.get() {
                    return Err(PortError::Failed {
                        port: "github",
                        message: "down".to_string(),
                    });
                }
                Ok(BaseReading {
                    ci: BaseCi::Green,
                    failed: Vec::new(),
                    head: None,
                })
            })
        };
        assert!(read("a", "main").is_err());
        failing.set(false);
        read("a", "main").unwrap();
        now.set(59);
        read("a", "main").unwrap();
        assert_eq!(reads.get(), 2, "a failed read alone is asked again at once");
        read("a", "next").unwrap();
        read("b", "main").unwrap();
        assert_eq!(reads.get(), 4);
        now.set(60);
        read("a", "main").unwrap();
        assert_eq!(reads.get(), 5);
        cache.forget("a");
        read("a", "main").unwrap();
        read("b", "main").unwrap();
        assert_eq!(reads.get(), 6);
    }

    fn green() -> Result<BaseReading, PortError> {
        Ok(BaseReading {
            ci: BaseCi::Green,
            failed: Vec::new(),
            head: None,
        })
    }

    #[test]
    fn a_drop_reaches_a_caller_already_waiting_for_the_reading() {
        let cache = MainStateCache::default();
        let reads = Cell::new(0);
        let fetch = || {
            reads.set(reads.get() + 1);
            green()
        };
        cache
            .read_with("a", "main", &|| Duration::ZERO, fetch)
            .unwrap();
        // The clock is asked once the caller holds the entry: a merge lands
        // between its asking and its being answered.
        let merged = || {
            cache.forget("a");
            Duration::ZERO
        };
        cache.read_with("a", "main", &merged, fetch).unwrap();
        assert_eq!(reads.get(), 2);
    }

    #[test]
    fn a_caller_arriving_after_a_drop_waits_for_the_read_in_flight() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::mpsc;

        let cache = MainStateCache::default();
        let reads = AtomicU32::new(0);
        let (second_read, second_reads) = mpsc::channel();
        std::thread::scope(|scope| {
            let zero = || Duration::ZERO;
            cache
                .read_with("a", "main", &zero, || {
                    if reads.fetch_add(1, Ordering::SeqCst) == 0 {
                        cache.forget("a");
                        let second_read = second_read.clone();
                        let (cache, reads) = (&cache, &reads);
                        scope.spawn(move || {
                            cache.read_with("a", "main", &|| Duration::ZERO, || {
                                reads.fetch_add(1, Ordering::SeqCst);
                                second_read.send(()).unwrap();
                                green()
                            })
                        });
                        // A request of its own would arrive at once.
                        assert!(
                            second_reads
                                .recv_timeout(Duration::from_millis(200))
                                .is_err(),
                            "the second caller read while the first was reading"
                        );
                    }
                    green()
                })
                .unwrap();
        });
        assert_eq!(reads.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_reading_in_hand_is_dropped_by_a_merge_and_hides_nothing_from_a_direct_read() {
        use crate::ports::github::{Squash, fake::FakeCodeHost};
        use crate::types::PrNumber;

        let github = FakeCodeHost::new();
        github.set_main_red("r", &["tests"]);
        github.queue_base_heads(&["h1", "h2", "h3"]);
        let head = || {
            read(&github, "repo", &|| Duration::ZERO)
                .unwrap()
                .head
                .unwrap()
                .0
        };
        assert_eq!(head(), "h1");
        assert_eq!(head(), "h1");
        // What the merge step asks goes to the host.
        assert_eq!(github.base_head("repo").unwrap().unwrap().0, "h2");
        assert_eq!(head(), "h1");
        // Dropped whether or not the merge goes through.
        let commit = CommitSha("c".to_string());
        let _ = github.merge("repo", PrNumber(1), &commit, &Squash::default());
        assert_eq!(head(), "h3");
    }
}
