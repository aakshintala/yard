//! The `release:<ticket>` commitments: each waited-on ticket's releases are
//! read on the PR refresh, once it has merged.

use super::Dispatcher;
use crate::conductor::{Releases, first_containing};
use crate::service::LaneReleases;
use crate::store::ReleaseWait;

impl Dispatcher {
    /// Fire the waits whose ticket is in a release, or closed unmerged.
    pub(super) fn fire_release_waits(&self) {
        let waits = match self.store.release_waits() {
            Ok(waits) => waits,
            Err(error) => {
                eprintln!("yardd: reading the release commitments: {error}");
                return;
            }
        };
        for wait in waits {
            if let Err(error) = self.look_for_release(&wait) {
                eprintln!("yardd: the release wait C-{}: {error}", wait.id);
            }
        }
    }

    fn look_for_release(&self, wait: &ReleaseWait) -> Result<(), crate::store::StoreError> {
        let ReleaseWait {
            id,
            ticket,
            counts,
            target,
        } = wait;
        let repo = &target.repo;
        if self
            .config
            .repos
            .get(repo)
            .is_some_and(|settings| settings.access_only)
        {
            return Ok(());
        }
        let Some(commit) = &target.merge else {
            if target.closed {
                let line = format!("{ticket} closed without a merge: no release will contain it");
                self.store.fire_released(*id, &line)?;
            }
            return Ok(());
        };
        let reads = LaneReleases(&*self.lanes);
        let mut compared = self.store.release_compared(*id)?;
        let found = reads.releases(repo).and_then(|releases| {
            first_containing(&reads, repo, releases, *counts, commit, &mut compared)
        });
        self.store.keep_release_compared(*id, &compared)?;
        match found {
            Ok(Some(tag)) => {
                let line = format!("release {tag} of {repo} contains {ticket}");
                self.store.fire_released(*id, &line)
            }
            Ok(None) => self.store.release_read(*id),
            Err(error) => {
                eprintln!("yardd: reading the releases of {repo}: {error}");
                let line = format!(
                    "the releases of {repo} can't be read, 3 times in a row: {error}. \
                     yardd goes on trying."
                );
                self.store.release_read_failed(*id, &line)
            }
        }
    }
}
