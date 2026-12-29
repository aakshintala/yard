//! The `release:<ticket>` commitments: each waited-on ticket's releases are
//! read on the PR refresh, once it has merged.

use super::Dispatcher;
use crate::conductor::{ConductorError, Releases, first_containing};
use crate::ports::PortError;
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
        let Some((commit, merged)) = &target.merge else {
            if target.closed {
                let line = format!("{ticket} closed without a merge: no release will contain it");
                self.store.fire_released(*id, &line)?;
            }
            return Ok(());
        };
        let reads = LaneReleases(&*self.lanes);
        let found = reads.releases(repo).and_then(|releases| {
            first_containing(&reads, repo, releases, *counts, commit, *merged)
        });
        match found {
            Ok(Some(tag)) => {
                let line = format!("release {tag} of {repo} contains {ticket}");
                self.store.fire_released(*id, &line)
            }
            Ok(None) => self.store.release_read(*id),
            // A rate limit passes: read again later.
            Err(ConductorError::Port(PortError::RateLimited { message, .. })) => {
                eprintln!("yardd: reading the releases of {repo}: {message}");
                Ok(())
            }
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
