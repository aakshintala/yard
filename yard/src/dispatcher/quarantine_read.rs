//! Reading each repo's quarantine on main, apart from any merge, so
//! `yard status` lists the entries that name a closed ticket whatever the
//! repo's merges are doing (t-1228, D-1228-1).

use super::*;
use crate::config::{QUARANTINE_DIR, QUARANTINE_FOLDERS};
use crate::store::entry_ticket;

/// How often a repo's quarantine on main is read.
pub(crate) const QUARANTINE_READ_EVERY: Duration = Duration::from_secs(300);

impl Dispatcher {
    /// For each repo that sets `merge_check`, once every
    /// [`QUARANTINE_READ_EVERY`]: read the entries on main and replace the
    /// repo's recorded list (`Store::set_stale_quarantine`), so an entry
    /// main repointed or deleted leaves it and a new one joins it. A read
    /// that fails is named and keeps the list as it was.
    pub(super) fn read_quarantine(&mut self) {
        let now = self.clock.monotonic();
        let due: Vec<String> = self
            .config
            .repos
            .iter()
            .filter(|(repo, settings)| {
                !settings.access_only
                    && settings.merge_check.is_some()
                    && self
                        .quarantine_reads
                        .get(*repo)
                        .is_none_or(|last| now >= *last + QUARANTINE_READ_EVERY)
            })
            .map(|(repo, _)| repo.clone())
            .collect();
        for repo in due {
            self.quarantine_reads.insert(repo.clone(), now);
            if let Err(error) = self.record_quarantine(&repo) {
                eprintln!("yardd: reading the quarantine on main of {repo}: {error}");
            }
        }
    }

    fn record_quarantine(&self, repo: &str) -> Result<(), String> {
        let mut named = Vec::new();
        for folder in QUARANTINE_FOLDERS {
            let dir = match folder {
                "" => QUARANTINE_DIR.to_string(),
                folder => format!("{QUARANTINE_DIR}/{folder}"),
            };
            let files = self
                .lanes
                .base_dir(repo, &dir)
                .map_err(|error| error.to_string())?;
            for (name, text) in files {
                if name != "README"
                    && let Some(ticket) = entry_ticket(&text)
                {
                    named.push((format!("{dir}/{name}"), ticket));
                }
            }
        }
        self.store
            .set_stale_quarantine(repo, &named)
            .map_err(|error| error.to_string())
    }
}
